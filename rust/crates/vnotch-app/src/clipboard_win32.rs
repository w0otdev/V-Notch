use crate::tray_capture::{Attempt, Kind, Policy};
use crate::tray_store::Payload;
use std::io;
use std::ptr;
use vnotch_core::clipboard::ClipboardCapture;
use vnotch_core::clipboard::classifier::is_local_drop_path;
use vnotch_rust::sys::m04::process_startup::resolve_process_name_and_exec_utf8;
use vnotch_rust::sys::m04::win32_misc as platform;
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows_sys::core::w;
use zeroize::Zeroizing;

const CF_HDROP: u32 = 15;
const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;
pub(super) const HTML: &str = "HTML Format";
pub(super) const RTF: &str = "Rich Text Format";
pub(super) const MAX_RICH_UNITS: usize = 2 * 1024 * 1024;
pub(super) const MAX_TEXT_UNITS: usize = 10 * 1024 * 1024;

pub(super) fn files(handle: HDROP) -> Option<ClipboardCapture> {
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

pub(super) fn registered(name: &str) -> io::Result<u32> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: The UTF-16 name is NUL terminated and live for the call.
    let id = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if id == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(id)
    }
}

pub(super) fn read_block(handle: HGLOBAL, limit: usize) -> io::Result<Zeroizing<Vec<u8>>> {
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

pub(super) fn rich_string(name: &str, bytes: &[u8]) -> String {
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

pub(super) fn sequence_number() -> u32 {
    // SAFETY: This query takes no pointers and transfers no resources.
    unsafe { GetClipboardSequenceNumber() }
}

pub(super) fn owner_pid(owner: i64) -> u32 {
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

pub(super) fn drop_units(paths: &[String]) -> io::Result<Vec<u16>> {
    if paths.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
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
            blocks.push(Block::new(
                // SAFETY: The caller supplies a terminated wide format name valid for this synchronous call.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
