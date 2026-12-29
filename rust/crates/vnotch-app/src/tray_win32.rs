//! Win32 clipboard ownership, OLE drag-and-drop, history notifications and explicit tray actions.
use super::{BLUR, NotchView, Preview, WM_MOUSELEAVE};
use crate::canvas::Rect;
use crate::tray::{
    CategoryPress, CategorySlotGeom, Hit, MenuNavKey, Modifiers, Overlay, TextMove, Tray,
};
use crate::tray_capture::{Attempt, Kind, Monitor, Policy};
use crate::tray_store::{Command, DropPayload, Feedback, History, HistorySettings, Payload};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io;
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
use vnotch_rust::sys::m04::process_startup::resolve_process_name_and_exec_utf8;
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
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_LBUTTON, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, IDC_CROSS, IDC_NO, IDC_SIZEALL, IDC_SIZEWE, KillTimer, LoadCursorW, MSG,
    PostMessageW, SM_CXDRAG, SM_CYDRAG, SetCursor, SetTimer, WM_CHAR, WM_DROPFILES,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SYSKEYDOWN,
};
use windows_sys::core::w;
use zeroize::Zeroizing;

const VK_F_KEY: usize = 0x46;
const GCS_COMPSTR: u32 = 0x0008;

const CF_TEXT_U16: u16 = 1;
const CF_DIB_U16: u16 = 8;
const CF_UNICODETEXT_U16: u16 = 13;
const CF_HDROP_U16: u16 = 15;
const CF_DIBV5_U16: u16 = 17;
const CF_HDROP: u32 = 15;
const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;
const HTML: &str = "HTML Format";
const RTF: &str = "Rich Text Format";
const ENTRY_DRAG_FORMAT: &str = "VNotch.ClipboardEntries";
const MAX_RICH_UNITS: usize = 2 * 1024 * 1024;
const MAX_TEXT_UNITS: usize = 10 * 1024 * 1024;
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

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: HWND) -> *mut c_void;
    fn ImmGetCompositionStringW(
        himc: *mut c_void,
        dwindex: u32,
        lpbuf: *mut c_void,
        dwbuflen: u32,
    ) -> i32;
    fn ImmReleaseContext(hwnd: HWND, himc: *mut c_void) -> i32;
}

fn read_ime_preedit(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    // SAFETY: Queries the thread-owned HWND's IME context synchronously and releases it.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return String::new();
        }
        let byte_len = ImmGetCompositionStringW(himc, GCS_COMPSTR, ptr::null_mut(), 0);
        let text = if byte_len > 0 && byte_len <= 1024 {
            let units = usize::try_from(byte_len).unwrap_or(0) / 2;
            let mut buf = vec![0u16; units];
            let bytes = u32::try_from(units * 2).unwrap_or(0);
            let got = ImmGetCompositionStringW(himc, GCS_COMPSTR, buf.as_mut_ptr().cast(), bytes);
            let count = usize::try_from(got.max(0)).unwrap_or(0) / 2;
            String::from_utf16_lossy(&buf[..count.min(buf.len())])
        } else {
            String::new()
        };
        ImmReleaseContext(hwnd, himc);
        text
    }
}

enum EscapeOutcome {
    Handled(Option<Command>),
    FallThrough,
}

fn step_tray_escape(tray: &mut Tray, slots: &[CategorySlotGeom], now: f64) -> EscapeOutcome {
    if tray.reorder.active.is_some() || tray.reorder.pressed.is_some() {
        tray.cancel_category_reorder_animated(slots, now);
        return EscapeOutcome::Handled(None);
    }
    if tray.cancel_lasso(now) {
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
    if !tray.query.is_empty() {
        tray.query.clear();
        tray.search_field.reset(now);
        tray.sync_overlay_motion(now);
        return EscapeOutcome::Handled(Some(Command::Refresh));
    }
    if tray.search {
        tray.clear_search_focus(now);
        return EscapeOutcome::Handled(None);
    }
    EscapeOutcome::FallThrough
}

fn alt_down() -> bool {
    // SAFETY: Read the Alt key state for the current input message.
    unsafe { GetKeyState(i32::from(VK_MENU)) < 0 }
}

pub(super) fn modifiers() -> Modifiers {
    // SAFETY: Reads only the modifier bits for the current UI message.
    unsafe {
        Modifiers {
            control: GetKeyState(i32::from(VK_CONTROL)) < 0,
            shift: GetKeyState(i32::from(VK_SHIFT)) < 0,
        }
    }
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

fn files(handle: HDROP) -> Option<ClipboardCapture> {
    // SAFETY: DragFinish or CloseClipboard runs only after the last query.
    // A null output returns the buffer size before we fill the owned slice.
    unsafe {
        let count = DragQueryFileW(handle, u32::MAX, ptr::null_mut(), 0);
        if !(1..=512).contains(&count) {
            return None;
        }
        let mut file_paths = Vec::new();
        for index in 0..count {
            let len = DragQueryFileW(handle, index, ptr::null_mut(), 0);
            if !(1..=32767).contains(&len) {
                return None;
            }
            let mut value = vec![0u16; len as usize + 1];
            if DragQueryFileW(handle, index, value.as_mut_ptr(), len + 1) != len {
                return None;
            }
            let path = String::from_utf16(&value[..len as usize]).ok()?;
            if !is_local_drop_path(&path) {
                return None;
            }
            file_paths.push(path);
        }
        Some(ClipboardCapture {
            file_paths,
            separate_files: true,
            ..Default::default()
        })
    }
}

struct Open;

impl Open {
    fn acquire(hwnd: HWND) -> io::Result<Self> {
        // SAFETY: hwnd belongs to the calling thread. The guard closes it on every path.
        if unsafe { OpenClipboard(hwnd) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self)
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: Only acquire constructs this guard after a successful open.
        unsafe { CloseClipboard() };
    }
}

pub(super) fn paste(hwnd: HWND) -> io::Result<String> {
    let _open = Open::acquire(hwnd)?;
    paste_text()
}

fn registered(name: &str) -> io::Result<u32> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: The UTF-16 name is NUL terminated and live for the call.
    let id = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if id == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(id)
    }
}

fn read_block(handle: HGLOBAL, limit: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Only clipboard memory handles or blocks we own reach this helper.
    // Copy the bounded span under the lock and retain no borrowed pointers.
    unsafe {
        let len = GlobalSize(handle);
        if len == 0 || len > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let source = GlobalLock(handle).cast::<u8>();
        if source.is_null() {
            return Err(io::Error::last_os_error());
        }
        let bytes = Zeroizing::new(std::slice::from_raw_parts(source, len).to_vec());
        GlobalUnlock(handle);
        Ok(bytes)
    }
}

fn available(format: u32) -> bool {
    // SAFETY: Win32 checks the integer format in the open clipboard.
    unsafe { IsClipboardFormatAvailable(format) != 0 }
}

fn read_format(format: u32, limit: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    // SAFETY: The caller holds Open and requests a memory-backed format.
    read_block(unsafe { GetClipboardData(format) }, limit)
}

fn allow_history(bytes: &[u8]) -> bool {
    bytes
        .first_chunk::<4>()
        .is_some_and(|v| u32::from_le_bytes(*v) != 0)
}

fn history_allowed() -> io::Result<bool> {
    for name in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
    ] {
        if available(registered(name)?) {
            return Ok(false);
        }
    }
    let id = registered("CanIncludeInClipboardHistory")?;
    Ok(!available(id) || allow_history(&read_format(id, 256)?))
}

fn ansi_rtf(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    // RTF hex escapes preserve the original code page, including multi-byte
    // character sets. Expanding a binary run would invalidate its byte count.
    if !data.starts_with(br"{\rtf") || data.windows(4).any(|part| part == br"\bin") {
        return String::new();
    }
    let escaped = data.iter().filter(|byte| !byte.is_ascii()).count();
    let length = data.len() + 3 * escaped;
    if length > MAX_RICH_UNITS {
        return String::new();
    }
    let mut text = String::with_capacity(length);
    for &byte in data {
        if byte.is_ascii() {
            text.push(char::from(byte));
        } else {
            text.push_str(r"\'");
            text.push(char::from(HEX[usize::from(byte >> 4)]));
            text.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    text
}

fn rich_string(name: &str, bytes: &[u8]) -> String {
    let data = bytes.split(|b| *b == 0).next().unwrap_or_default();
    let Ok(value) = std::str::from_utf8(data) else {
        return if name == RTF {
            ansi_rtf(data)
        } else {
            String::new()
        };
    };
    if value.encode_utf16().count() <= MAX_RICH_UNITS {
        value.to_owned()
    } else {
        String::new()
    }
}

fn rich_text(name: &str) -> io::Result<String> {
    let format = registered(name)?;
    if !available(format) {
        return Ok(String::new());
    }
    match read_format(format, MAX_RICH_UNITS * 4 + 16) {
        Ok(bytes) => Ok(rich_string(name, &bytes)),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => Ok(String::new()),
        Err(err) => Err(err),
    }
}

fn read_text_formats() -> io::Result<ClipboardCapture> {
    let mut capture = ClipboardCapture::default();
    if available(CF_UNICODETEXT) {
        capture.text = paste_text()?;
    }
    if capture.text.encode_utf16().count() <= MAX_RICH_UNITS {
        capture.html = rich_text(HTML)?;
        capture.rtf = rich_text(RTF)?;
    }
    Ok(capture)
}

fn sequence_number() -> u32 {
    // SAFETY: The sequence number is a snapshot and requires no buffer.
    unsafe { GetClipboardSequenceNumber() }
}

fn owner_pid(owner: i64) -> u32 {
    if owner == 0 {
        return 0;
    }
    platform::get_window_thread_process_id(owner).1
}

fn file_paths() -> io::Result<Vec<String>> {
    if !available(CF_HDROP) {
        return Ok(Vec::new());
    }
    // SAFETY: The clipboard lends this HDROP until the Open guard is dropped.
    let handle = unsafe { GetClipboardData(CF_HDROP) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    files(handle)
        .map(|capture| capture.file_paths)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn dib_snapshot(open: Open) -> crate::Result<Vec<u8>> {
    let format = if available(CF_DIBV5) {
        CF_DIBV5
    } else {
        CF_DIB
    };
    let mut bytes = read_format(format, crate::tray_image::MAX_FRAME)?;
    drop(open);
    Ok(crate::tray_image::from_dib(&mut bytes)?)
}

fn png_snapshot(open: Open, png: u32) -> crate::Result<Vec<u8>> {
    use crate::tray_image::MAX_FRAME;
    use vnotch_core::clipboard::preview::{MAX_DROP_PIXELS, reencode_to_png};
    let bytes = read_format(png, MAX_FRAME)?;
    drop(open);
    Ok(reencode_to_png(&bytes, MAX_DROP_PIXELS, MAX_FRAME)?)
}

fn image_snapshot(open: Open, png: u32, sequence: u32) -> crate::Result<Vec<u8>> {
    if !available(png) {
        return dib_snapshot(open);
    }
    match png_snapshot(open, png) {
        Ok(image) => Ok(image),
        Err(error) => {
            // A malformed PNG can coexist with a valid DIB. Verify the new lock
            // still covers the same, history-eligible copy before reading it.
            let fallback = Open::acquire(ptr::null_mut())?;
            if sequence_number() != sequence
                || !history_allowed()?
                || !(available(CF_DIBV5) || available(CF_DIB))
            {
                return Err(error);
            }
            dib_snapshot(fallback)
        }
    }
}

fn payload_kind(policy: Option<&Policy>, paths: &[String], png: u32) -> Option<Kind> {
    let image = available(png) || available(CF_DIBV5) || available(CF_DIB);
    if let Some(filters) = policy {
        filters.choose(paths, image)
    } else if !paths.is_empty() {
        Some(Kind::Files)
    } else if image {
        Some(Kind::Image)
    } else {
        Some(Kind::Text)
    }
}

fn read_payload(open: Open, sequence: u32, policy: Option<&Policy>) -> crate::Result<Attempt> {
    let paths = file_paths()?;
    let png = registered("PNG")?;
    let Some(kind) = payload_kind(policy, &paths, png) else {
        return Ok(Attempt::Ignore);
    };
    let mut clip = if policy.map_or(kind == Kind::Text, |filters| filters.text) {
        read_text_formats()?
    } else {
        ClipboardCapture::default()
    };
    match kind {
        Kind::Image => clip.image_png = Some(image_snapshot(open, png, sequence)?),
        Kind::Files => {
            clip.file_paths = paths;
            clip.separate_files = policy.is_none();
        }
        Kind::Text => {
            if clip.text.is_empty() && clip.html.is_empty() && clip.rtf.is_empty() {
                return Ok(Attempt::Ignore);
            }
        }
    }
    Ok(Attempt::Read(Box::new(clip)))
}

fn snapshot(open: Open, sequence: u32, policy: Option<&Policy>) -> crate::Result<Attempt> {
    if sequence == 0 || sequence_number() != sequence || !history_allowed()? {
        return Ok(Attempt::Ignore);
    }
    let owner = platform::get_clipboard_owner();
    let pid = owner_pid(owner);
    if let Some(filters) = policy
        && (pid == std::process::id()
            || !filters.enabled()
            || (available(CF_HDROP) && !filters.files && !filters.images))
    {
        return Ok(Attempt::Ignore);
    }
    let source = if owner == 0 {
        owner_pid(platform::get_foreground_window())
    } else {
        pid
    };
    let mut result = read_payload(open, sequence, policy)?;
    if sequence != sequence_number() {
        return Ok(Attempt::Ignore);
    }
    if let Attempt::Read(clip) = &mut result
        && let Some((name, executable)) = resolve_process_name_and_exec_utf8(source)
    {
        clip.source_app = name;
        clip.source_executable = executable;
    }
    Ok(result)
}

pub(crate) fn read_snapshot(sequence: u32, policy: &Policy) -> crate::Result<Attempt> {
    if sequence != sequence_number() {
        return Ok(Attempt::Ignore);
    }
    let Ok(open) = Open::acquire(ptr::null_mut()) else {
        return Ok(Attempt::Busy);
    };
    snapshot(open, sequence, Some(policy))
}

pub(crate) fn read_history_clip(sequence: u32) -> crate::Result<ClipboardCapture> {
    match snapshot(Open::acquire(ptr::null_mut())?, sequence, None)? {
        Attempt::Read(clip) => Ok(*clip),
        _ => Err("Clipboard changed or unavailable for history".into()),
    }
}

fn paste_text() -> io::Result<String> {
    // SAFETY: The system owns the block. Read at most GlobalSize bytes and
    // copy the text before unlocking. Never retain an OS pointer.
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let len = GlobalSize(handle) / 2;
        if len == 0 || len > MAX_TEXT_UNITS + 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let source = GlobalLock(handle).cast::<u16>();
        if source.is_null() {
            return Err(io::Error::last_os_error());
        }
        let units = std::slice::from_raw_parts(source, len);
        let text = units
            .iter()
            .position(|&ch| ch == 0)
            .and_then(|end| String::from_utf16(&units[..end]).ok());
        GlobalUnlock(handle);
        text.ok_or_else(|| io::ErrorKind::InvalidData.into())
    }
}

struct Block {
    format: u32,
    handle: HGLOBAL,
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: We own only allocations which haven't been accepted by Windows.
        unsafe { GlobalFree(self.handle) };
    }
}

impl Block {
    fn new(format: u32, units: &[u16]) -> io::Result<Self> {
        // SAFETY: u16 slices have no padding and the bytes are only borrowed
        // for a copy into a separate Windows allocation.
        let bytes = unsafe {
            std::slice::from_raw_parts(units.as_ptr().cast(), std::mem::size_of_val(units))
        };
        Self::bytes(format, bytes)
    }

    fn bytes(format: u32, bytes: &[u8]) -> io::Result<Self> {
        if format == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Allocate the complete initialized byte span and release
        // our lock before handing ownership to Windows.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let block = Self { format, handle };
            let dest = GlobalLock(handle).cast::<u8>();
            if dest.is_null() {
                return Err(io::Error::last_os_error());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), dest, bytes.len());
            GlobalUnlock(handle);
            Ok(block)
        }
    }
}

fn drop_units(paths: &[String]) -> io::Result<Vec<u16>> {
    if paths.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // DROPFILES contains five little-endian DWORDs, with pFiles in bytes and fWide set.
    let mut units = vec![20, 0, 0, 0, 0, 0, 0, 0, 1, 0];
    for path in paths {
        if path.contains('\0') || path.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        units.extend(path.encode_utf16().chain([0]));
    }
    units.push(0);
    Ok(units)
}

fn blocks(payload: &Payload) -> io::Result<Vec<Block>> {
    let mut blocks = Vec::new();
    if payload.private {
        for (name, flag) in [
            (w!("ExcludeClipboardContentFromMonitorProcessing"), 1),
            (w!("CanIncludeInClipboardHistory"), 0),
            (w!("CanUploadToCloudClipboard"), 0),
        ] {
            // SAFETY: These names are static NUL-terminated UTF-16 strings.
            blocks.push(Block::new(
                unsafe { RegisterClipboardFormatW(name) },
                &[flag, 0],
            )?);
        }
    }
    if !payload.files.is_empty() {
        blocks.push(Block::new(CF_HDROP, &drop_units(&payload.files)?)?);
    }
    if let Some(bitmap) = &payload.image {
        blocks.push(Block::bytes(registered("PNG")?, &bitmap.png)?);
        blocks.push(Block::bytes(CF_DIBV5, &bitmap.dib)?);
    }
    if payload.has_text() {
        append_text(&mut blocks, payload)?;
    }
    Ok(blocks)
}

fn append_text(blocks: &mut Vec<Block>, payload: &Payload) -> io::Result<()> {
    for (name, value) in [(HTML, &payload.html), (RTF, &payload.rtf)] {
        if !value.is_empty() {
            if value.contains('\0') {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let mut terminated = Zeroizing::new(value.as_bytes().to_vec());
            terminated.push(0);
            blocks.push(Block::bytes(registered(name)?, &terminated)?);
        }
    }
    if payload.text.contains('\0') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let units = zeroize::Zeroizing::new(payload.text.encode_utf16().chain([0]).collect::<Vec<_>>());
    blocks.push(Block::new(CF_UNICODETEXT, &units)?);
    Ok(())
}

pub(super) fn copy_text(hwnd: HWND, text: &str) -> io::Result<()> {
    let mut payload = Payload::default();
    payload.text.push_str(text);
    copy(hwnd, &payload)
}

pub(super) fn copy(hwnd: HWND, payload: &Payload) -> io::Result<()> {
    let data = blocks(payload)?;
    if payload.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let _open = Open::acquire(hwnd)?;
    // SAFETY: Prepare every allocation before replacing the clipboard. A successful
    // transfer relinquishes the block. Roll back an incomplete multi-format write.
    unsafe {
        if EmptyClipboard() == 0 {
            return Err(io::Error::last_os_error());
        }
        for block in data {
            if SetClipboardData(block.format, block.handle).is_null() {
                let err = io::Error::last_os_error();
                EmptyClipboard();
                return Err(err);
            }
            std::mem::forget(block);
        }
    }
    Ok(())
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
        // SAFETY: OLE passes live `this` and borrowed `pdataobj` for the callback duration.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        // SAFETY: `from_raw_borrowed` borrows `pdataobj` without altering refcounts.
        let effect = if let Some(data) =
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
        // SAFETY: OLE passes a live `OleDropTarget` pointer for this callback.
        let target = unsafe { &*this.cast::<OleDropTarget>() };
        // SAFETY: Borrows `pdataobj` synchronously without modifying COM refcounts.
        let effect = if let Some(data) =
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

impl OleDropSession {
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
        if !self.hwnd.is_null() {
            // SAFETY: Stops any pending 150ms drag-leave debounce timer on the owning HWND.
            unsafe { KillTimer(self.hwnd, DROP_LEAVE_TIMER) };
        }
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
    pub(super) shortcut: crate::tray_hotkey::Registration,
    focused: bool,
    history: Option<History>,
    icons: Option<crate::tray_image::IconWorker>,
    listener: Option<i64>,
    monitor: Monitor,
    exported: Option<Payload>,
    high: Option<u16>,
    ole_drop: OleDropSession,
    card_drag_start: Option<(EntryId, (f64, f64))>,
    pending_drag: Option<PendingCardDrag>,
    cat_strip_drag: Option<(f64, f64)>,
    text_drag: u8,
    pending_import: u8,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.ole_drop.revoke();
        self.stop_listening();
    }
}

impl Session {
    fn stop_listening(&mut self) {
        if let Some(hwnd) = self.listener.take() {
            let _ = platform::remove_clipboard_format_listener(hwnd);
        }
    }

    pub(super) fn configure(&mut self, hwnd: HWND, data: &super::NotchSettings, probe: bool) {
        self.shortcut
            .configure((!probe).then_some(hwnd as i64), &data.clipboard_hotkey);
        self.monitor.configure(data);
        // WPF listens for compact feedback independently of history filters.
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

    fn decode(&mut self, value: usize) -> Option<char> {
        decode_character(&mut self.high, value)
    }
}

pub(super) fn decode_character(pending: &mut Option<u16>, value: usize) -> Option<char> {
    let unit = u16::try_from(value).ok()?;
    if (0xd800..=0xdbff).contains(&unit) {
        *pending = Some(unit);
        return None;
    }
    let high = pending.take();
    if (0xdc00..=0xdfff).contains(&unit) {
        return char::decode_utf16([high?, unit]).next()?.ok();
    }
    char::from_u32(u32::from(unit))
}

impl Preview {
    pub(super) fn clipboard_shortcut(
        &mut self,
        msg: &MSG,
        now: f64,
        ms: i64,
    ) -> crate::Result<bool> {
        if self.panels.spotlight_owns_notch
            || !self.clipboard.shortcut.matches(msg.wParam, msg.lParam)
            || !self.view.toggle_clipboard(now)
        {
            return Ok(false);
        }
        self.hover_due = None;
        self.dismiss_status_menus(now);
        self.check_visibility(ms)?;
        Ok(true)
    }

    pub(super) fn register_ole_drop(&mut self) {
        if self.probe {
            return;
        }
        self.clipboard.ole_drop.register(self.hwnd);
        self.sync_drop_bridge(0.0);
        self.prewarm_clipboard();
    }

    fn prewarm_clipboard(&mut self) {
        if self.probe || self.clipboard.history.is_some() {
            return;
        }
        let Ok(worker) = self.clipboard.worker(self.hwnd) else {
            return;
        };
        let request = self.view.tray.request(Command::Refresh);
        if !worker.send(request) {
            self.view.tray.pending = false;
        }
    }

    pub(super) fn revoke_ole_drop(&mut self) {
        self.clipboard.ole_drop.revoke();
    }

    pub(super) fn handle_drop_timer(&mut self, msg_id: usize, now: f64) -> bool {
        if msg_id != DROP_LEAVE_TIMER || self.view.running() {
            return false;
        }
        self.complete_drop_leave(!super::outside_shell(), now)
    }

    fn cancel_drop_leave_timer(&self) {
        if !self.hwnd.is_null() {
            // SAFETY: Cancels timer `DROP_LEAVE_TIMER` owned by this thread's HWND.
            unsafe { KillTimer(self.hwnd, DROP_LEAVE_TIMER) };
        }
    }

    fn schedule_drop_leave_timer(&self) {
        if !self.hwnd.is_null() {
            // SAFETY: Arms a 150ms screen-geometry debounce timer (`ID = 7`) on this HWND.
            unsafe { SetTimer(self.hwnd, DROP_LEAVE_TIMER, DROP_LEAVE_DELAY_MS, None) };
        }
    }

    fn complete_drop_leave(&mut self, cursor_inside: bool, now: f64) -> bool {
        self.cancel_drop_leave_timer();
        if cursor_inside {
            return false;
        }
        self.clipboard.ole_drop.drag_active = false;
        self.view.tray.set_drop_hover(false, now);
        self.view.tray.set_drop_category_hover(None, true, now);
        self.view.tray.set_drop_category_scroll(None, now);
        let collapse = std::mem::take(&mut self.clipboard.ole_drop.auto_expanded);
        if collapse && self.view.target() != NotchView::Compact {
            self.view.navigate(NotchView::Compact, now);
        }
        true
    }

    fn sync_drop_bridge(&mut self, now: f64) {
        let mut state = self.clipboard.ole_drop.bridge.borrow_mut();
        if !self.clipboard.active && !state.tray_active && state.category_pills.is_empty() {
            return;
        }
        let width = self.view.frame(now).width;
        let needs_pills = self.clipboard.active
            && (self.clipboard.ole_drop.drag_active
                || !state.tray_active
                || state.category_pills.is_empty()
                || !self.view.tray.cards_scrolling());
        state.hwnd = self.hwnd;
        state.geom = BridgeGeom {
            scale: self.surface.scale,
            notch_width: width,
            island: self.view.island,
        };
        state.tray_active = self.clipboard.active;
        if !self.clipboard.active {
            state.category_pills.clear();
        } else if needs_pills {
            state.category_pills = self
                .surface
                .renderer
                .tray
                .as_ref()
                .map_or_else(Vec::new, crate::tray_view::TrayView::category_pills);
        }
    }

    fn allow_network_artwork(&self) -> bool {
        let s = &self.view.settings;
        !s.enable_local_only_mode && s.enable_online_artwork_lookup
    }

    fn drain_drop_actions(&mut self, now: f64) -> bool {
        let actions: Vec<DropAction> = self
            .clipboard
            .ole_drop
            .bridge
            .borrow_mut()
            .queue
            .drain(..)
            .collect();
        let mut changed = false;
        for action in actions {
            changed |= self.apply_drop_action(action, now);
        }
        changed
    }

    fn apply_drop_action(&mut self, action: DropAction, now: f64) -> bool {
        match action {
            DropAction::Enter => self.on_drop_enter(now),
            DropAction::HoverCategory {
                category,
                supported,
                scroll_x,
            } => {
                self.cancel_drop_leave_timer();
                self.hover_due = None;
                self.view.tray.set_drop_category_scroll(scroll_x, now);
                self.view
                    .tray
                    .set_drop_category_hover(category.as_deref(), supported, now)
            }
            DropAction::Leave => {
                self.view.tray.set_drop_category_hover(None, true, now);
                self.view.tray.set_drop_category_scroll(None, now);
                self.schedule_drop_leave_timer();
                true
            }
            DropAction::DropRejected(cat) => {
                self.finish_drop_hover(now);
                self.view
                    .tray
                    .message(crate::tray::category_reject_reason(&cat), now);
                true
            }
            DropAction::DropEntries { category, ids } => self.on_drop_entries(category, ids, now),
            DropAction::DropData(input) => self.on_drop_data(input, now),
        }
    }

    fn on_drop_enter(&mut self, now: f64) -> bool {
        self.cancel_drop_leave_timer();
        self.hover_due = None;
        self.clipboard.ole_drop.drag_active = true;
        self.clipboard.ole_drop.auto_expanded |= self.view.target() == NotchView::Compact;
        self.view.tray.set_motion_mode(self.reduced_motion);
        self.view.tray.set_drop_hover(true, now);
        if self.view.target() != NotchView::Secondary {
            self.view.navigate(NotchView::Secondary, now);
        }
        true
    }

    fn finish_drop_hover(&mut self, now: f64) {
        self.cancel_drop_leave_timer();
        self.hover_due = None;
        self.clipboard.ole_drop.drag_active = false;
        self.clipboard.ole_drop.auto_expanded = false;
        self.view.tray.set_drop_hover(false, now);
        self.view.tray.set_drop_category_hover(None, true, now);
        self.view.tray.set_drop_category_scroll(None, now);
    }

    fn on_drop_entries(&mut self, category: String, ids: Vec<EntryId>, now: f64) -> bool {
        self.finish_drop_hover(now);
        if ids.is_empty() {
            return true;
        }
        if category == "Personal" && !self.view.tray.data.unlocked {
            if let Some(cmd) = self.view.tray.queue_personal_entries(&ids, &[], now) {
                self.submit(cmd, now);
            }
            return true;
        }
        self.view.tray.select_category_direct(&category);
        self.submit(Command::AssignCategory { ids, category }, now);
        true
    }

    fn queue_locked_personal_drop(&mut self, payload: DropPayload, now: f64) {
        let cmd = if payload.file_paths.is_empty() {
            self.view.tray.queue_personal_payload(payload, now)
        } else {
            self.view
                .tray
                .queue_personal_entries(&[], &payload.file_paths, now)
        };
        if let Some(cmd) = cmd {
            self.submit(cmd, now);
        }
    }

    fn on_drop_data(&mut self, input: DropDataInput, now: f64) -> bool {
        self.finish_drop_hover(now);
        if self.view.target() != NotchView::Secondary {
            self.view.navigate(NotchView::Secondary, now);
            let _ = self.sync_tray(now);
        }
        if input.too_many_files {
            self.view.tray.message("clipboard.tooManyFiles", now);
            return true;
        }
        let target = input
            .category
            .unwrap_or_else(|| self.view.tray.category.clone());
        if !eval_drop_category_payload(&target, &input.payload.eval_input()) {
            let reason = crate::tray::category_reject_reason(&target);
            self.view.tray.message(reason, now);
            return true;
        }
        if target == "Personal" && !self.view.tray.data.unlocked {
            self.queue_locked_personal_drop(*input.payload, now);
            return true;
        }
        let category = (target != "All").then_some(target);
        if let Some(cat) = &category {
            self.view.tray.select_category_direct(cat);
        }
        let allow_network = self.allow_network_artwork();
        let command = Command::ImportDrop {
            payload: input.payload,
            category,
            allow_network,
        };
        self.submit(command, now);
        true
    }

    pub(super) fn try_tray_escape(&mut self, now: f64) -> bool {
        if !self.clipboard.active {
            return false;
        }
        let had_drag = has_active_tray_drag(&self.clipboard, &self.view.tray);
        self.clipboard.card_drag_start = None;
        self.clipboard.pending_drag = None;
        if self.clipboard.cat_strip_drag.take().is_some() {
            let reduced = self.view.tray.reduced_motion();
            self.view.tray.categories.release_overscroll(now, reduced);
        }
        self.clipboard.text_drag = 0;
        let slots = self.category_slots();
        match step_tray_escape(&mut self.view.tray, &slots, now) {
            EscapeOutcome::Handled(cmd) => {
                if had_drag {
                    self.finish_aborted_drag(now);
                }
                if let Some(command) = cmd {
                    self.submit(command, now);
                }
                self.play_tray_cue(InteractionCue::Click);
                true
            }
            EscapeOutcome::FallThrough if had_drag => {
                self.finish_aborted_drag(now);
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
        if let Some(panel) = self.surface.renderer.tray.as_ref() {
            if !panel.category_slots.is_empty() {
                self.view
                    .tray
                    .sync_category_pill(&panel.category_slots, now);
            }
            self.view
                .tray
                .set_search_edge_fades(panel.search_edge_mask, now);
        } else {
            self.view.tray.set_search_edge_fades(0, now);
        }
    }

    fn poll_expired_history(&mut self, now: f64) -> bool {
        if !self.clipboard.expired() {
            return false;
        }
        self.view.tray.history_changed();
        if self.view.tray.search_ready() {
            self.submit(Command::Refresh, now);
        }
        true
    }

    pub(super) fn refresh_clipboard(&mut self, now: f64) -> bool {
        let mut changed = self.drain_drop_actions(now);
        if let Some(icons) = &self.clipboard.icons {
            icons.ack_wake();
        }
        if let Some(history) = &self.clipboard.history {
            history.ack_wake();
        }
        let received = self.receive_tray(now);
        if self.clipboard.active {
            changed |= received;
            changed |= self.poll_card_drag(now);
            changed |= self.view.tray.poll_icons(now);
            changed |= self.view.tray.poll_thumbnails_at(now);
            changed |= self.poll_expired_history(now);
        }
        changed |= self.drain_history_events(now);
        changed
    }

    fn drain_history_events(&mut self, now: f64) -> bool {
        let Some(history) = &self.clipboard.history else {
            return false;
        };
        let mut updates = Vec::new();
        history.drain_captures(&mut updates);
        if updates.is_empty() {
            return false;
        }
        let mut history_dirty = false;
        for event in updates {
            match event {
                Feedback::None => history_dirty = true,
                Feedback::PartialImport(saved, failed) => {
                    history_dirty = true;
                    self.view.tray.partial_import(saved, failed, now);
                }
                Feedback::Message(key) => self.view.tray.message(key, now),
                Feedback::Approval(item) => self.view.tray.enqueue_approval(item, now),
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
        if !self.clipboard.active {
            return false;
        }
        if history_dirty {
            self.view.tray.history_changed();
        }
        true
    }

    pub(super) fn editing(&self) -> bool {
        self.view.timer.input().is_some()
            || self.clipboard.focused
            || self.panels.keyboard_focus.is_some()
    }

    pub(super) fn tray_waiting(&self) -> bool {
        self.clipboard.active
            && (self.view.tray.pending
                || self.view.tray.loading_thumbnails()
                || self.view.tray.loading_icons()
                || self
                    .view
                    .tray
                    .status
                    .is_some_and(|(_, end)| end.is_finite()))
    }

    fn release_tray_capture(&self) {
        if !self.hwnd.is_null() {
            // SAFETY: Release capture only when owned by this window on its UI thread.
            unsafe {
                if GetCapture() == self.hwnd {
                    ReleaseCapture();
                }
            }
        }
    }

    fn finish_aborted_drag(&mut self, now: f64) {
        self.view.tray.end_press(now);
        self.release_tray_capture();
    }

    fn cancel_active_tray_drags(&mut self, now: f64) {
        let slots = self.category_slots();
        clear_session_drags(&mut self.clipboard, &mut self.view.tray, &slots, now);
        self.release_tray_capture();
    }

    fn on_tray_active_changed(&mut self, active: bool, now: f64) {
        self.clipboard.active = active;
        self.clipboard.focused = active;
        self.clipboard.high = None;
        self.clipboard.card_drag_start = None;
        self.clipboard.pending_drag = None;
        if !self.clipboard.ole_drop.registered() {
            accept_files(self.hwnd, active);
        }
        if active {
            self.view.prepare_tray();
            if self.clipboard.ole_drop.drag_active {
                self.view.tray.set_drop_hover(true, now);
            }
            self.submit(Command::Refresh, now);
        } else {
            self.cancel_drop_leave_timer();
            self.cancel_active_tray_drags(now);
            self.view.tray.set_hover(&Hit::Background, now);
            self.close_private(now);
            self.view.tray.clear_closing_menu();
        }
    }

    pub(super) fn sync_tray(&mut self, now: f64) -> crate::Result<()> {
        let active = self.view.target() == NotchView::Secondary;
        self.view.tray.set_motion_mode(self.reduced_motion);
        if self.clipboard.active != active {
            self.on_tray_active_changed(active, now);
        }
        if active {
            self.view.tray.show_approval_at(now);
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
            if let Some(worker) = &self.clipboard.history {
                self.view
                    .tray
                    .sync_thumbnails(self.surface.scale, &worker.thumbnails);
            }
            if !self.probe
                && let Some(icons) = self.clipboard.icon_worker(self.hwnd)
            {
                self.view.tray.sync_icons(&icons.jobs);
            }
        }
        self.sync_drop_bridge(now);
        Ok(())
    }

    fn close_private(&mut self, now: f64) {
        let needs_lock = self.view.tray.strip_private_cache();
        let tray = &mut self.view.tray;
        tray.dismiss_overlay_animated(now);
        tray.search = false;
        tray.end_press(now);
        tray.release(&Hit::Background);
        if needs_lock {
            self.surface.renderer.tray = None;
            self.submit(Command::Lock, now);
        }
    }

    fn submit(&mut self, command: Command, now: f64) {
        if self.view.tray.pending && self.clipboard.active && matches!(command, Command::Refresh) {
            self.view.tray.defer_search(Some(command));
            return;
        }
        if matches!(command, Command::Import(..) | Command::ImportDrop { .. }) {
            self.clipboard.pending_import = 1;
            self.view.tray.set_import_progress(Some(0.45), now);
        }
        let worker = match self.clipboard.worker(self.hwnd) {
            Ok(worker) => worker,
            Err(error) => {
                crate::media::report(format_args!("Starting tray: {error}"));
                self.view.tray.message("clipboard.error", now);
                return;
            }
        };
        let request = self.view.tray.request(command);
        if !worker.send(request) {
            self.view.tray.pending = false;
            self.clipboard.pending_import = 0;
            self.view.tray.set_import_progress(None, now);
            self.view.tray.message("clipboard.error", now);
        }
    }

    fn receive_tray(&mut self, now: f64) -> bool {
        let mut changed = false;
        let mut copied_ok = false;
        if let Some(worker) = &self.clipboard.history {
            for reply in worker.receive() {
                changed = true;
                if let Some(mut value) = self.view.tray.receive(reply, now)
                    && self.clipboard.focused
                {
                    let key = if copy(self.hwnd, &value).is_ok() {
                        value.text = zeroize::Zeroizing::default();
                        self.clipboard.exported = (!value.files.is_empty()).then_some(value);
                        let ids = self.view.tray.take_pending_copy_ids();
                        self.view.tray.mark_copied(&ids, now);
                        copied_ok = true;
                        "clipboard.copied"
                    } else {
                        "clipboard.error"
                    };
                    self.view.tray.message(key, now);
                }
            }
        }
        if copied_ok {
            self.play_tray_cue(InteractionCue::Confirm);
        }
        changed |= self.post_receive_tray(changed, now);
        changed
    }

    fn post_receive_tray(&mut self, changed: bool, now: f64) -> bool {
        if self.clipboard.pending_import != 0 && !self.view.tray.pending {
            self.clipboard.pending_import = 0;
            self.view.tray.set_import_progress(None, now);
        }
        if !self.clipboard.active && changed {
            let _ = self.view.tray.strip_private_cache();
        }
        let mut extra = false;
        if self.view.tray.take_scroll_categories_end() {
            let width = self
                .surface
                .renderer
                .tray
                .as_ref()
                .map_or(0.0, |p| p.category_width);
            let limit = (width - self.view.tray.width + 40.0).max(0.0);
            let reduced = self.view.tray.reduced_motion();
            self.view.tray.categories.scroll_to(limit, now, reduced);
            extra = true;
        }
        if let Some(cmd) = self.view.tray.take_pending_move_personal() {
            self.submit(cmd, now);
            extra = true;
        }
        if self.view.tray.has_pending_personal_drop() {
            let allow_network = self.allow_network_artwork();
            for cmd in self.view.tray.take_personal_drop_flush(now, allow_network) {
                self.submit(cmd, now);
            }
            extra = true;
        }
        extra
    }

    pub(super) fn tray_hit(&self, point: (f64, f64)) -> Hit {
        self.surface
            .renderer
            .tray
            .as_ref()
            .map_or(Hit::Background, |page| page.hit(point))
    }

    fn category_slots(&self) -> Vec<CategorySlotGeom> {
        self.surface
            .renderer
            .tray
            .as_ref()
            .map_or_else(Vec::new, |page| page.category_slots.clone())
    }

    pub(super) fn tick_tray(&mut self, now: f64) -> bool {
        let mut changed = self.receive_tray(now);
        let slots = if self.view.tray.reorder.active.is_some() {
            self.category_slots()
        } else {
            Vec::new()
        };
        let width = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(0.0, |page| page.category_width);
        if !slots.is_empty() {
            changed |= self
                .view
                .tray
                .step_category_reorder_scroll(&slots, width, now);
        }
        let tray = &mut self.view.tray;
        changed |= tray.step(now, width);
        changed |= tray.masks.values().any(|mask| mask.due(now));
        changed |= tray.poll_thumbnails_at(now);
        tray.sync_viewport_cards(now);
        if self.clipboard.expired() {
            tray.history_changed();
        }
        if tray.should_load_more() {
            self.submit(Command::LoadMore, now);
            return true;
        }
        if tray.search_ready() {
            self.submit(Command::Refresh, now);
            return true;
        }
        changed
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
        if !matches!(self.view.tray.overlay, Overlay::None) {
            return false;
        }
        let Hit::Category(name) = hit else {
            return false;
        };
        let Some(slot) = self.category_slots().into_iter().find(|s| s.id == *name) else {
            return false;
        };
        self.view.tray.begin_category_press(CategoryPress {
            id: name.clone(),
            start: point,
            grip_x: (point.0 - 20.0 - slot.x).clamp(0.0, slot.width),
            width: slot.width,
            height: 28.0,
        });
        self.view.tray.begin_press(hit, now);
        true
    }

    pub(super) fn tray_press(&mut self, point: (f64, f64), now: f64) -> bool {
        let hit = self.tray_hit(point);
        if point.1 < 34.0
            && hit == Hit::Background
            && matches!(self.view.tray.overlay, Overlay::None)
        {
            return false;
        }
        self.clipboard.focused = true;
        self.clipboard.card_drag_start = None;
        self.clipboard.pending_drag = None;
        self.clipboard.cat_strip_drag = None;
        self.clipboard.text_drag = 0;
        let mods = modifiers();
        let capture_press = hit != Hit::Background
            || (matches!(self.view.tray.overlay, Overlay::None) && point.1 >= 38.0);
        if capture_press {
            // SAFETY: Capture the press through release, including drags outside the tray.
            unsafe { SetCapture(self.hwnd) };
        }
        if self.try_begin_category_press(&hit, point, now) {
            self.play_tray_cue(InteractionCue::Select);
            return true;
        }
        if self.try_begin_text_or_strip_drag((&hit, point), mods, now) {
            return true;
        }
        self.begin_card_or_lasso_press(&hit, (point, mods), now);
        let card = matches!(hit, Hit::Card(_));
        self.dispatch_tray_press(hit, mods, now);
        if card && (self.panels.double_click || alt_down()) {
            self.view.tray.clear_held();
        }
        true
    }

    fn try_begin_text_or_strip_drag(
        &mut self,
        (hit, point): (&Hit, (f64, f64)),
        mods: Modifiers,
        now: f64,
    ) -> bool {
        if matches!(self.view.tray.overlay, Overlay::None)
            && *hit == Hit::Background
            && (38.0..=72.0).contains(&point.1)
        {
            self.clipboard.cat_strip_drag = Some((point.0, self.view.tray.categories.offset));
            return true;
        }
        if matches!(hit, Hit::Search | Hit::LabelField | Hit::ResetField) {
            let target = if *hit == Hit::Search { 1 } else { 2 };
            if target == 1 {
                self.view.tray.search = true;
            }
            self.place_text_cursor((point.0, target), mods.shift, now);
            if self.panels.double_click {
                if let Some((text, field, _)) = self.view.tray.active_text_field() {
                    field.select_word(text, now);
                }
            } else {
                self.clipboard.text_drag = target;
            }
            self.view.tray.sync_overlay_motion(now);
            return true;
        }
        false
    }

    fn active_field_text(&self, is_search: bool) -> Option<String> {
        match (&self.view.tray.overlay, is_search) {
            (Overlay::Label(name), false) => Some(name.clone()),
            (Overlay::ResetPersonal(txt), false) => Some(txt.clone()),
            (_, true) => Some(self.view.tray.query.clone()),
            _ => None,
        }
    }

    fn place_text_cursor(&mut self, (x, target): (f64, u8), extend: bool, now: f64) {
        let is_search = target == 1;
        let Some(text) = self.active_field_text(is_search) else {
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
            .map_or(text.len(), |page| {
                page.text_byte_at(&text, (em, rel_x), scale)
            });
        let field = if is_search {
            &mut self.view.tray.search_field
        } else {
            &mut self.view.tray.modal_field
        };
        field.place(&text, (byte_pos, now), extend);
    }

    fn begin_card_or_lasso_press(
        &mut self,
        hit: &Hit,
        (point, mods): ((f64, f64), Modifiers),
        now: f64,
    ) {
        if !matches!(self.view.tray.overlay, Overlay::None) {
            return;
        }
        let was_selected = matches!(hit, Hit::Card(id) if self.view.tray.selected.contains(id));
        if let Hit::Card(id) = hit
            && was_selected
            && !mods.control
            && !mods.shift
        {
            self.clipboard.card_drag_start = Some((*id, point));
            return;
        }
        let start_lasso =
            matches!(hit, Hit::Card(_)) || (*hit == Hit::Background && point.1 >= 76.0);
        if start_lasso && !self.panels.double_click {
            self.view.tray.begin_lasso(point, mods, now);
        }
    }

    fn dispatch_tray_press(&mut self, hit: Hit, mods: Modifiers, now: f64) {
        let cue = press_sound_cue(&hit);
        self.view.tray.begin_press(&hit, now);
        let prev_cat = self.view.tray.category.clone();
        if let Some(command) = self.view.tray.press_at(hit, mods, now) {
            self.submit(command, now);
        }
        if self.view.tray.category != prev_cat {
            let slots = self.category_slots();
            let width = self
                .surface
                .renderer
                .tray
                .as_ref()
                .map_or(0.0, |p| p.category_width);
            self.view.tray.sync_category_pill(&slots, now);
            self.view.tray.ensure_category_visible(&slots, width, now);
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
            self.view.tray.categories.release_overscroll(now, reduced);
            return true;
        }
        let lasso_ended = if msg.message == WM_LBUTTONUP {
            self.view.tray.finish_lasso()
        } else {
            self.view.tray.cancel_lasso(now)
        };
        if lasso_ended {
            self.view.tray.end_press(now);
            return true;
        }
        let point = (msg.message == WM_LBUTTONUP).then(|| self.point(msg.lParam, now));
        let hit = point.map_or(Hit::Background, |p| self.tray_hit(p));
        if self.view.tray.reorder.active.is_some() {
            return self.finish_category_reorder_release(point, now);
        }
        if let Some(press) = self.view.tray.reorder.pressed.take() {
            self.view.tray.end_press(now);
            if hit == Hit::Category(press.id.clone()) {
                self.dispatch_tray_press(Hit::Category(press.id), modifiers(), now);
            }
            return true;
        }
        self.finish_tray_button_release(&hit, now)
    }

    fn finish_tray_button_release(&mut self, hit: &Hit, now: f64) -> bool {
        let rebound = self.view.tray.end_press(now);
        if matches!(hit, Hit::Card(_)) {
            let mods = modifiers();
            if mods.shift || mods.control || alt_down() {
                self.view.tray.clear_held();
            }
        }
        let menu_was_open = matches!(self.view.tray.overlay, Overlay::Menu(..));
        if let Some(command) = self.view.tray.release(hit) {
            self.submit(command, now);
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

    fn finish_category_reorder_release(&mut self, point: Option<(f64, f64)>, now: f64) -> bool {
        let slots = self.category_slots();
        if let Some(pt) = point {
            self.view.tray.update_category_reorder(pt, &slots, now);
            if let Some(cmd) = self.view.tray.complete_category_reorder(&slots, now) {
                self.submit(cmd, now);
            }
        } else {
            self.view.tray.cancel_category_reorder_animated(&slots, now);
        }
        self.view.tray.end_press(now);
        true
    }

    fn drag_card_entries(&self, fallback_id: EntryId) -> Vec<(EntryId, ClipboardKind)> {
        let entries = self.view.tray.selected_entries();
        if !entries.is_empty() {
            return entries;
        }
        self.view
            .tray
            .data
            .page
            .cards
            .iter()
            .find(|c| c.entry.id == fallback_id)
            .map_or_else(Vec::new, |c| vec![(c.entry.id, c.entry.kind)])
    }

    fn start_card_drag(&mut self, fallback_id: EntryId, now: f64) {
        self.view.tray.clear_held();
        self.view.tray.end_press(now);
        if self.view.tray.selected_has_personal() && !self.view.tray.data.unlocked {
            self.release_tray_capture();
            return;
        }
        let entries = self.drag_card_entries(fallback_id);
        let ids = entries.iter().map(|(id, _)| *id).collect();
        let Some(reply) = self
            .clipboard
            .history
            .as_ref()
            .and_then(|worker| worker.export_selection(ids))
        else {
            self.release_tray_capture();
            self.view.tray.message("clipboard.error", now);
            return;
        };
        self.clipboard.pending_drag = Some(PendingCardDrag {
            fallback: fallback_id,
            entries,
            reply,
        });
    }

    fn poll_card_drag(&mut self, now: f64) -> bool {
        let Some(pending) = self.clipboard.pending_drag.take() else {
            return false;
        };
        // SAFETY: Query the owning UI thread's capture and current mouse state before entering OLE.
        let held = unsafe { GetCapture() == self.hwnd && GetKeyState(i32::from(VK_LBUTTON)) < 0 };
        if !held
            || !self.clipboard.focused
            || !matches!(self.view.tray.overlay, Overlay::None)
            || self.drag_card_entries(pending.fallback) != pending.entries
            || (self.view.tray.selected_has_personal() && !self.view.tray.data.unlocked)
        {
            self.release_tray_capture();
            return true;
        }
        match pending.reply.try_recv() {
            Err(crossbeam_channel::TryRecvError::Empty) => {
                self.clipboard.pending_drag = Some(pending);
                return false;
            }
            Ok(Some(mut payload)) => {
                self.release_tray_capture();
                self.run_ole_card_drag(&mut payload, pending.entries, now);
            }
            _ => {
                self.release_tray_capture();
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
        self.sync_drop_bridge(now);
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

    fn paste_selection(&mut self, now: f64) -> Option<Command> {
        let tray = &mut self.view.tray;
        if tray.pending {
            return None;
        }
        let is_search = matches!(tray.overlay, Overlay::None) && tray.search;
        if let Some((text, field, limit)) = tray.active_text_field() {
            if let Ok(clip) = paste(self.hwnd) {
                if field.insert(text, &clip, (limit, now)) && is_search {
                    return Some(Command::Refresh);
                }
            } else {
                tray.message("clipboard.readError", now);
            }
            return None;
        }
        if !matches!(tray.overlay, Overlay::None) {
            return None;
        }
        tray.paste(sequence_number())
    }

    fn handle_text_clipboard_char(&mut self, ch: char, now: f64) -> CharAction {
        let is_search = matches!(self.view.tray.overlay, Overlay::None) && self.view.tray.search;
        let hwnd = self.hwnd;
        let Some((text, field, _)) = self.view.tray.active_text_field() else {
            return CharAction::Pass;
        };
        match ch {
            '\u{3}' => {
                let sel = field.selected_text(text).to_owned();
                if !sel.is_empty() {
                    let _ = copy_text(hwnd, &sel);
                }
                CharAction::Consumed(None)
            }
            '\u{18}' => {
                let cmd = field.cut(text, now).and_then(|cut| {
                    let _ = copy_text(hwnd, &cut);
                    is_search.then_some(Command::Refresh)
                });
                CharAction::Consumed(cmd)
            }
            '\u{7f}' => {
                let changed = field.backspace(text, true, now);
                CharAction::Consumed((changed && is_search).then_some(Command::Refresh))
            }
            _ => CharAction::Pass,
        }
    }

    fn tray_key(&mut self, msg: &MSG, now: f64) -> bool {
        let command = if msg.message == WM_KEYDOWN {
            if self.view.tray.search || !matches!(self.view.tray.overlay, Overlay::None) {
                return false;
            }
            self.view.tray.press_at(Hit::Delete, modifiers(), now)
        } else if let Some(ch) = self.clipboard.decode(msg.wParam) {
            if let Some((_, field, _)) = self.view.tray.active_text_field() {
                field.preedit.clear();
            }
            if ch == '\u{16}' {
                self.paste_selection(now)
            } else {
                match self.handle_text_clipboard_char(ch, now) {
                    CharAction::Consumed(cmd) => cmd,
                    CharAction::Pass => self.view.tray.character_at(ch, now),
                }
            }
        } else {
            None
        };
        self.finish_tray_command(command, now)
    }

    fn finish_tray_command(&mut self, command: Option<Command>, now: f64) -> bool {
        let query_edit = matches!(command, Some(Command::Refresh));
        if let Some(cmd) = self.view.tray.defer_search(command) {
            self.submit(cmd, now);
        }
        self.view.tray.sync_overlay_motion(now);
        if query_edit {
            self.schedule(now);
        }
        !query_edit
    }

    fn tray_drop(&mut self, handle: usize, now: f64) {
        let drop = DropFiles(handle as HDROP);
        let capture = files(drop.0);
        if self.clipboard.active && !self.view.running() {
            if let Some(command) = capture.and_then(|c| self.view.tray.import(c)) {
                self.submit(command, now);
            } else {
                self.view.tray.message("clipboard.saveError", now);
            }
        }
    }

    pub(super) fn release_clipboard(&mut self) {
        // SAFETY: A queued notification may refer to our own replacement write.
        if unsafe { GetClipboardOwner() } != self.hwnd {
            self.clipboard.exported = None;
        }
    }

    fn tray_right_click(&mut self, lparam: isize, now: f64) -> Option<bool> {
        if has_active_tray_drag(&self.clipboard, &self.view.tray) {
            return None;
        }
        if self.view.tray.close_menu_animated(now) {
            return Some(true);
        }
        let point = self.point(lparam, now);
        if !self
            .view
            .tray
            .open_menu_at(&self.tray_hit(point), point, now)
        {
            return None;
        }
        self.clipboard.focused = true;
        self.play_tray_cue(InteractionCue::Menu);
        Some(true)
    }

    pub(super) fn tray_event(&mut self, msg: &MSG, now: f64) -> crate::Result<Option<bool>> {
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
            WM_IME_COMPOSITION if self.clipboard.focused => Ok(Some(self.tray_ime(false))),
            WM_IME_ENDCOMPOSITION if self.clipboard.focused => Ok(Some(self.tray_ime(true))),
            WM_CHAR if self.clipboard.focused => Ok(Some(self.tray_key(msg, now))),
            WM_KEYDOWN | WM_SYSKEYDOWN if self.clipboard.focused => Ok(self.tray_keydown(msg, now)),
            _ => Ok(None),
        }
    }

    fn tray_ime(&mut self, ended: bool) -> bool {
        let preedit = if ended {
            String::new()
        } else {
            read_ime_preedit(self.hwnd)
        };
        if let Some((_, field, _)) = self.view.tray.active_text_field() {
            field.preedit = preedit;
            return true;
        }
        false
    }

    fn tray_keydown(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        let vk = msg.wParam;
        if vk == usize::from(VK_ESCAPE) {
            return self.try_tray_escape(now).then_some(true);
        }
        if matches!(self.view.tray.overlay, Overlay::Menu(..)) {
            return self.tray_menu_keydown(vk, now);
        }
        let mods = modifiers();
        if mods.control && vk == VK_F_KEY && matches!(self.view.tray.overlay, Overlay::None) {
            self.view.tray.focus_search(now);
            return Some(true);
        }
        if let Some(handled) = self.tray_text_keydown(vk, mods, now) {
            return Some(handled);
        }
        self.tray_nav_or_delete_keydown(msg, mods, now)
    }

    fn tray_menu_keydown(&mut self, vk: usize, now: f64) -> Option<bool> {
        let nav = match vk {
            x if x == usize::from(VK_UP) => MenuNavKey::Up,
            x if x == usize::from(VK_DOWN) => MenuNavKey::Down,
            x if x == usize::from(VK_LEFT) => MenuNavKey::Left,
            x if x == usize::from(VK_RIGHT) => MenuNavKey::Right,
            x if x == usize::from(VK_RETURN) => MenuNavKey::Enter,
            _ => return None,
        };
        if let Some(cmd) = self.view.tray.menu_key(nav, now) {
            self.submit(cmd, now);
        }
        Some(true)
    }

    fn tray_text_keydown(&mut self, vk: usize, mods: Modifiers, now: f64) -> Option<bool> {
        let is_search = matches!(self.view.tray.overlay, Overlay::None) && self.view.tray.search;
        let (text, field, _) = self.view.tray.active_text_field()?;
        let dir = match vk {
            x if x == usize::from(VK_LEFT) => Some(TextMove::Left),
            x if x == usize::from(VK_RIGHT) => Some(TextMove::Right),
            x if x == usize::from(VK_HOME) => Some(TextMove::Home),
            x if x == usize::from(VK_END) => Some(TextMove::End),
            _ => None,
        };
        if let Some(move_dir) = dir {
            field.move_cursor(text, (move_dir, mods), now);
            return Some(true);
        }
        if vk == usize::from(VK_DELETE) {
            let changed = field.delete(text, mods.control, now);
            if changed && is_search {
                return Some(self.finish_tray_command(Some(Command::Refresh), now));
            }
            return Some(true);
        }
        None
    }

    fn tray_nav_or_delete_keydown(&mut self, msg: &MSG, mods: Modifiers, now: f64) -> Option<bool> {
        let vk = msg.wParam;
        if alt_down() && (vk == usize::from(VK_LEFT) || vk == usize::from(VK_RIGHT)) {
            let delta = if vk == usize::from(VK_LEFT) { -1 } else { 1 };
            if let Some(cmd) = self.view.tray.reorder_active_category_by(delta) {
                self.submit(cmd, now);
            }
            return Some(true);
        }
        if msg.message == WM_KEYDOWN {
            let nav = match vk {
                x if x == usize::from(VK_LEFT) => Some(TextMove::Left),
                x if x == usize::from(VK_RIGHT) => Some(TextMove::Right),
                x if x == usize::from(VK_HOME) => Some(TextMove::Home),
                x if x == usize::from(VK_END) => Some(TextMove::End),
                _ => None,
            };
            if let Some(dir) = nav
                && self.view.tray.navigate_cards(dir, mods.shift, now)
            {
                self.play_tray_cue(InteractionCue::Select);
                return Some(true);
            }
            if vk == usize::from(VK_SPACE) && self.view.tray.toggle_focused_card(now) {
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
        self.clipboard.focused = false;
        self.clipboard.high = None;
        self.cancel_active_tray_drags(now);
        self.view.tray.set_hover(&Hit::Background, now);
        self.close_private(now);
        true
    }

    fn step_category_reorder_drag(&mut self, pressed: bool, point: (f64, f64), now: f64) -> bool {
        let slots = self.category_slots();
        if !pressed {
            self.view.tray.cancel_category_reorder_animated(&slots, now);
            return true;
        }
        let threshold = self.drag_threshold();
        if self.view.tray.reorder.active.is_some()
            || self
                .view
                .tray
                .try_begin_category_reorder(point, threshold, now)
        {
            self.view.tray.update_category_reorder(point, &slots, now);
            let valid = self
                .view
                .tray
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

    fn step_cat_strip_drag(&mut self, pressed: bool, x: f64, now: f64) -> bool {
        let Some((start_x, start_off)) = self.clipboard.cat_strip_drag else {
            return false;
        };
        let reduced = self.view.tray.reduced_motion();
        if !pressed {
            self.clipboard.cat_strip_drag = None;
            self.view.tray.categories.release_overscroll(now, reduced);
            return true;
        }
        let width = self
            .surface
            .renderer
            .tray
            .as_ref()
            .map_or(0.0, |p| p.category_width);
        let limit = (width - self.view.tray.width + 40.0).max(0.0);
        let raw = start_off - (x - start_x);
        let clamped = raw.clamp(0.0, limit);
        self.view.tray.categories.offset = clamped;
        self.view
            .tray
            .categories
            .set_overscroll(clamped - raw, reduced);
        // SAFETY: Sets the horizontal resize cursor while dragging the category strip.
        unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE)) };
        true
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
        if self.step_cat_strip_drag(pressed, point.0, now)
            || ((self.view.tray.reorder.pressed.is_some()
                || self.view.tray.reorder.active.is_some())
                && self.step_category_reorder_drag(pressed, point, now))
        {
            if !pressed {
                self.finish_aborted_drag(now);
            }
            return true;
        }
        if self.view.tray.lasso_active() {
            if pressed && self.view.tray.update_lasso(point, now) {
                // SAFETY: Sets the crosshair cursor during active marquee lasso selection.
                unsafe { SetCursor(LoadCursorW(ptr::null_mut(), IDC_CROSS)) };
            } else if !pressed {
                self.view.tray.finish_lasso();
                self.finish_aborted_drag(now);
            }
            return true;
        }
        self.step_card_ole_drag(pressed, point, now)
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
            self.start_card_drag(id, now);
            return true;
        }
        false
    }

    pub(super) fn wheel_point(&mut self, lparam: isize, now: f64) -> (f64, f64) {
        let [x_lo, x_hi, y_lo, y_hi, ..] = lparam.to_le_bytes();
        let mut client = POINT {
            x: i32::from(i16::from_le_bytes([x_lo, x_hi])),
            y: i32::from(i16::from_le_bytes([y_lo, y_hi])),
        };
        if !self.hwnd.is_null() {
            // SAFETY: Converts screen-relative wheel coordinates to this window's client space.
            unsafe { ScreenToClient(self.hwnd, &raw mut client) };
        }
        let scale = self.surface.scale.max(0.5);
        let width = self.view.frame(now).width;
        let left = (f64::from(crate::render::WIDTH) - width) * 0.5;
        let top = if self.view.island { 8.0 } else { 0.0 };
        (
            f64::from(client.x) / scale - left,
            f64::from(client.y) / scale - top,
        )
    }

    fn coalesce_wheel_delta(&self, msg: &MSG) -> f64 {
        f64::from(super::coalesce_wheel_delta(self.hwnd, msg))
    }

    fn tray_wheel(&mut self, msg: &MSG, now: f64) -> bool {
        let was_scrolling = self.view.tray.scrolling();
        let raw = self.coalesce_wheel_delta(msg);
        let (_, y) = self.wheel_point(msg.lParam, now);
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
        // When smooth scroll is already driven by FrameClock, let the next vsync tick
        // paint the updated target instead of firing redundant mid-frame repaints.
        self.view.tray.reduced_motion() || !was_scrolling || !self.clock.animating()
    }

    fn tray_pointer(&mut self, msg: &MSG, now: f64) -> crate::Result<bool> {
        if msg.message == WM_MOUSEWHEEL || msg.message == WM_MOUSEHWHEEL {
            return Ok(self.tray_wheel(msg, now));
        }
        let hit = if msg.message == WM_MOUSELEAVE {
            Hit::Background
        } else {
            let point = self.point(msg.lParam, now);
            if self.handle_tray_drag_move(msg, point, now) {
                return Ok(true);
            }
            self.tray_hit(point)
        };
        let was_background = self.view.tray.hover == Hit::Background;
        if !self.view.tray.set_hover(&hit, now) {
            return Ok(false);
        }
        if was_background {
            self.track_leave()?;
        }
        Ok(true)
    }
}

enum CharAction {
    Pass,
    Consumed(Option<Command>),
}

fn has_active_tray_drag(session: &Session, tray: &Tray) -> bool {
    session.card_drag_start.is_some()
        || session.pending_drag.is_some()
        || session.cat_strip_drag.is_some()
        || session.text_drag != 0
        || tray.reorder.active.is_some()
        || tray.reorder.pressed.is_some()
        || tray.lasso_active()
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
        tray.categories.release_overscroll(now, reduced);
    }
    tray.search_field.preedit.clear();
    tray.modal_field.preedit.clear();
    tray.cancel_lasso(now);
    tray.cancel_category_reorder_animated(slots, now);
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
    fn ansi_rtf_preserves_code_page_bytes_without_reencoding_html() {
        let data = b"{\\rtf1\\ansi\\ansicpg1252 caf\xe9 \x80}\0ignored";
        assert_eq!(
            rich_string(RTF, data),
            r"{\rtf1\ansi\ansicpg1252 caf\'e9 \'80}"
        );
        assert!(rich_string(HTML, data).is_empty());
        assert!(rich_string(RTF, b"{\\rtf1\\bin1 \xe9}").is_empty());
    }

    #[test]
    fn html_and_rtf_blocks_roundtrip_without_touching_the_system_clipboard() -> io::Result<()> {
        let mut payload = Payload::default();
        payload.html.push_str("<b>Tiếng Việt</b>");
        payload.rtf.push_str(r"{\rtf1 hello}");
        payload.private = true;
        let formats = blocks(&payload)?;
        for (name, expected) in [(HTML, &payload.html), (RTF, &payload.rtf)] {
            let id = registered(name)?;
            let block = formats.iter().find(|b| b.format == id).unwrap();
            let bytes = read_block(block.handle, 1024)?;
            assert_eq!(rich_string(name, &bytes), **expected);
            assert_eq!(bytes.as_slice()[expected.len()], 0);
        }
        assert!(formats.iter().any(|b| b.format == CF_UNICODETEXT));
        let marker = registered("CanIncludeInClipboardHistory")?;
        let block = formats.iter().find(|b| b.format == marker).unwrap();
        assert!(!allow_history(&read_block(block.handle, 256)?));
        assert!(!allow_history(&[1, 0]));
        assert!(allow_history(&[1, 0, 0, 0]));
        Ok(())
    }

    #[test]
    fn shell_drop_is_wide_double_terminated_and_preserves_original_paths() -> io::Result<()> {
        let paths = [r"C:\data\sổ.txt".to_owned(), r"C:\data\🌲.md".to_owned()];
        let units = drop_units(&paths)?;
        assert_eq!(&units[..10], &[20, 0, 0, 0, 0, 0, 0, 0, 1, 0]);
        assert_eq!(
            String::from_utf16(&units[10..]).unwrap(),
            format!("{}\0{}\0\0", paths[0], paths[1])
        );
        assert!(drop_units(&["C:\\a\0b".into()]).is_err());
        assert!(drop_units(&[]).is_err());
        Ok(())
    }

    #[test]
    fn keyboard_input_survives_surrogate_pairs_and_incomplete_characters() {
        let mut session = Session::default();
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
    fn ole_drag_enter_auto_expands_and_leave_timer_collapses_when_outside() {
        let mut session = OleDropSession::default();
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })
        .unwrap();
        assert_eq!(view.target(), NotchView::Compact);
        session.drag_active = true;
        session.auto_expanded |= view.target() == NotchView::Compact;
        view.tray.set_drop_hover(true, 0.0);
        view.navigate(NotchView::Secondary, 0.0);
        assert!(session.auto_expanded && view.target() == NotchView::Secondary);
        view.tray.step(140.0, 920.0);
        assert!((view.tray.drop_feedback_pose().glow - 0.65).abs() < 1e-6);
        let collapse = std::mem::take(&mut session.auto_expanded);
        assert!(collapse);
        view.tray.set_drop_hover(false, 200.0);
        view.navigate(NotchView::Compact, 200.0);
        assert_eq!(view.target(), NotchView::Compact);
        assert!(!session.auto_expanded);
    }

    #[test]
    fn tray_escape_dismisses_one_layer_at_a_time_in_priority_order() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        tray.focus_search(0.0);
        tray.character_at('x', 5.0);
        tray.overlay = Overlay::Menu(id, 40.0, 120.0);
        tray.begin_lasso((30.0, 110.0), Modifiers::default(), 10.0);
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
        assert!(tray.reorder.pressed.is_none() && tray.lasso_active());
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 30.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(!tray.lasso_active() && matches!(tray.overlay, Overlay::Menu(..)));
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 40.0),
            EscapeOutcome::Handled(None)
        ));
        assert!(matches!(tray.overlay, Overlay::None) && tray.closing_menu().is_some());
        assert!(matches!(
            step_tray_escape(&mut tray, &slots, 50.0),
            EscapeOutcome::Handled(Some(Command::Refresh))
        ));
        assert!(tray.query.is_empty() && tray.search);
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
        tray.search_field.preedit = "đ".into();
        tray.begin_lasso((30.0, 110.0), Modifiers::default(), 10.0);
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
        assert!(tray.close_menu_animated(25.0) && tray.closing_menu().is_some());
        tray.clear_closing_menu();
        assert!(!has_active_tray_drag(&session, &tray));
        assert!(tray.search_field.preedit.is_empty());
        assert_eq!(tray.hover, Hit::Background);
        assert!(tray.closing_menu().is_none());
    }
}
