//! Shell icon and thumbnail extraction via Win32 Shell + GDI with RAII handle cleanup.

use std::ffi::c_void;
use std::fs;
use std::io::Read;
use std::path::Path;

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::platform::{
    IconSlotCache, can_probe_local_filesystem_path, can_probe_local_filesystem_path_u16,
    classify_file_icon_extension, is_safe_msc_xml_text, parse_msc_icon_xml,
};
use windows::Win32::Foundation::SIZE;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF};
use windows::core::PCWSTR;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, RGBQUAD,
    SelectObject,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::Controls::{HIMAGELIST, ILD_TRANSPARENT, ImageList_GetIcon};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_SYSICONINDEX,
    SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, GetIconInfo, HICON, ICONINFO,
};

use crate::sys::m03::to_wide_null;

struct ComScope {
    initialized: bool,
}

impl ComScope {
    fn enter() -> Self {
        // SAFETY: `CoInitializeEx` joins the calling thread's COM apartment; RPC_E_CHANGED_MODE
        // returns an error HRESULT (`initialized == false`), which is safe and expected on STA threads.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED.cast_unsigned()) };
        Self {
            initialized: hr >= 0,
        }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Matches a successful `CoInitializeEx` call on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct OwnedHicon(HICON);

impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned Win32 `HICON` handle destroyed once.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct OwnedHbitmap(HBITMAP);

impl Drop for OwnedHbitmap {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned Win32 `HBITMAP` handle destroyed once.
            unsafe {
                let _ = DeleteObject(self.0.cast());
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct OwnedMemoryDc(HDC);

impl OwnedMemoryDc {
    fn create() -> Result<Self, VnCoreError> {
        // SAFETY: Creates a memory DC compatible with the primary screen.
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if dc.is_null() {
            return Err(VnCoreError::Failure("CreateCompatibleDC failed".to_owned()));
        }
        Ok(Self(dc))
    }
}

impl Drop for OwnedMemoryDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `CreateCompatibleDC` and is deleted once.
            unsafe {
                let _ = DeleteDC(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

const MAX_SHORTCUT_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SHORTCUT_INSPECT_BYTES: u64 = 256 * 1024;
const LNK_EXT_NUL: [u16; 5] = [0x002E, 0x006C, 0x006E, 0x006B, 0];
const URL_EXT_NUL: [u16; 5] = [0x002E, 0x0075, 0x0072, 0x006C, 0];

fn strip_nul(path_nul: &[u16]) -> Result<&[u16], VnCoreError> {
    if path_nul.is_empty() || path_nul.last().copied() != Some(0) {
        return Err(VnCoreError::InvalidArg("path must be NUL-terminated"));
    }
    let body = &path_nul[..path_nul.len() - 1];
    if body.is_empty() || body.contains(&0) {
        return Err(VnCoreError::InvalidArg(
            "path must be non-empty without embedded NUL",
        ));
    }
    Ok(body)
}

fn is_safe_extension_token_u16(path: &[u16]) -> bool {
    if path.len() < 2 || path.len() > 32 || path[0] != u16::from(b'.') {
        return false;
    }
    !path
        .windows(2)
        .any(|w| w == [u16::from(b'.'), u16::from(b'.')])
        && path[1..].iter().all(|&c| {
            c >= 0x21 && c != u16::from(b'\\') && c != u16::from(b'/') && c != u16::from(b':')
        })
}

fn is_safe_apps_folder_u16(path: &[u16]) -> bool {
    const PREFIX: &[u8] = b"shell:AppsFolder\\";
    if path.len() <= PREFIX.len() || path.len() > 280 {
        return false;
    }
    let matches_prefix = path[..PREFIX.len()]
        .iter()
        .zip(PREFIX.iter())
        .all(|(&u, &b)| u8::try_from(u).is_ok_and(|c| c.eq_ignore_ascii_case(&b)));
    if !matches_prefix {
        return false;
    }
    let app_id = &path[PREFIX.len()..];
    !app_id
        .windows(2)
        .any(|w| w == [u16::from(b'.'), u16::from(b'.')])
        && !app_id.iter().any(|&c| {
            c < 0x20 || c == u16::from(b'\\') || c == u16::from(b'/') || c == u16::from(b':')
        })
}

fn u16_eq_ascii_ci(slice: &[u16], ascii: &[u8]) -> bool {
    slice.len() == ascii.len()
        && slice
            .iter()
            .zip(ascii.iter())
            .all(|(&u, &b)| u8::try_from(u).is_ok_and(|c| c.eq_ignore_ascii_case(&b)))
}

fn shortcut_kind_u16(path: &[u16]) -> Option<&'static [u16]> {
    let start = path
        .iter()
        .rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))
        .map_or(0, |idx| idx + 1);
    let mut name = &path[start..];
    if let Some(colon) = name.iter().position(|&c| c == u16::from(b':')) {
        name = &name[..colon];
    }
    while let Some(&last) = name.last() {
        if last == u16::from(b' ') || last == u16::from(b'\t') || last == u16::from(b'.') {
            name = &name[..name.len() - 1];
        } else {
            break;
        }
    }
    if name.len() >= 4 && u16_eq_ascii_ci(&name[name.len() - 4..], b".lnk") {
        Some(&LNK_EXT_NUL)
    } else if name.len() >= 4 && u16_eq_ascii_ci(&name[name.len() - 4..], b".url") {
        Some(&URL_EXT_NUL)
    } else {
        None
    }
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| {
        w.iter()
            .zip(needle.iter())
            .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    })
}

fn contains_utf16le_ci(haystack: &[u8], ascii_needle: &[u8]) -> bool {
    let byte_len = ascii_needle.len() * 2;
    haystack.windows(byte_len).any(|w| {
        ascii_needle
            .iter()
            .enumerate()
            .all(|(i, &b)| w[i * 2].eq_ignore_ascii_case(&b) && w[i * 2 + 1] == 0)
    })
}

fn bytes_contain_remote_ref(bytes: &[u8]) -> bool {
    const PATTERNS: [&[u8]; 5] = [b"\\\\", b"//", b"http:", b"https:", b"file:"];
    PATTERNS
        .iter()
        .any(|pat| contains_ascii_ci(bytes, pat) || contains_utf16le_ci(bytes, pat))
}

fn shortcut_has_remote_ref(path_u16: &[u16]) -> bool {
    let Ok(path) = String::from_utf16(path_u16) else {
        return true;
    };
    let Ok(file) = fs::File::open(&path) else {
        return true;
    };
    let Ok(meta) = file.metadata() else {
        return true;
    };
    if !meta.is_file() || meta.len() > MAX_SHORTCUT_FILE_BYTES {
        return true;
    }
    let mut buf = Vec::new();
    if file
        .take(MAX_SHORTCUT_INSPECT_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return true;
    }
    bytes_contain_remote_ref(&buf)
}

fn unsafe_shortcut_ext_nul(path_u16: &[u16]) -> Option<&'static [u16]> {
    let ext_nul = shortcut_kind_u16(path_u16)?;
    shortcut_has_remote_ref(path_u16).then_some(ext_nul)
}

fn call_sh_get_file_info(
    path_ptr: *const u16,
    attrs: u32,
    info: &mut SHFILEINFOW,
    flags: u32,
) -> usize {
    let size = u32::try_from(std::mem::size_of::<SHFILEINFOW>()).unwrap_or(692);
    // SAFETY: `path_ptr` is NUL-terminated UTF-16 and `info` is valid stack storage.
    unsafe { SHGetFileInfoW(path_ptr, attrs, &raw mut *info, size, flags) }
}

/// Calls `SHGetFileInfoW(SHGFI_ICON | flags)` and returns the caller-owned raw `HICON` handle.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn get_file_info_icon_raw(
    path_nul: &[u16],
    file_attributes: u32,
    flags: u32,
) -> Result<isize, VnCoreError> {
    let body = strip_nul(path_nul)?;
    let use_attr = (flags & SHGFI_USEFILEATTRIBUTES) != 0;
    if !(can_probe_local_filesystem_path_u16(body) || use_attr && is_safe_extension_token_u16(body))
    {
        return Err(VnCoreError::InvalidArg("unsafe shell icon path"));
    }
    let fallback_ext = (!use_attr).then(|| unsafe_shortcut_ext_nul(body)).flatten();
    let (target_ptr, target_attrs, target_flags) = match fallback_ext {
        Some(ext_nul) => (
            ext_nul.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            SHGFI_ICON | SHGFI_USEFILEATTRIBUTES | (flags & (SHGFI_SMALLICON | SHGFI_LARGEICON)),
        ),
        None => (path_nul.as_ptr(), file_attributes, SHGFI_ICON | flags),
    };
    let _com = ComScope::enter();
    let mut info = SHFILEINFOW::default();
    let res = call_sh_get_file_info(target_ptr, target_attrs, &mut info, target_flags);
    if res == 0 || info.hIcon.is_null() {
        return Err(VnCoreError::Failure(
            "SHGetFileInfoW icon failed".to_owned(),
        ));
    }
    Ok(info.hIcon as isize)
}

/// Extracts the base shell image-list icon without shortcut overlay, returning raw `HICON`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn get_base_icon_raw(path_nul: &[u16], small_icon: bool) -> Result<isize, VnCoreError> {
    let body = strip_nul(path_nul)?;
    if !can_probe_local_filesystem_path_u16(body) {
        return Err(VnCoreError::InvalidArg("unsafe shell base icon path"));
    }
    let size_flag = if small_icon {
        SHGFI_SMALLICON
    } else {
        SHGFI_LARGEICON
    };
    let (target_ptr, target_attrs, target_flags) = match unsafe_shortcut_ext_nul(body) {
        Some(ext_nul) => (
            ext_nul.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES | size_flag,
        ),
        None => (path_nul.as_ptr(), 0, SHGFI_SYSICONINDEX | size_flag),
    };
    let _com = ComScope::enter();
    let mut info = SHFILEINFOW::default();
    let image_list = call_sh_get_file_info(target_ptr, target_attrs, &mut info, target_flags);
    if image_list == 0 {
        return Err(VnCoreError::Failure(
            "SHGetFileInfoW image list failed".to_owned(),
        ));
    }
    let himl = isize::from_ne_bytes(image_list.to_ne_bytes()) as HIMAGELIST;
    // SAFETY: `image_list` is the non-zero HIMAGELIST returned by `SHGetFileInfoW`.
    let icon = unsafe { ImageList_GetIcon(himl, info.iIcon, ILD_TRANSPARENT) };
    if icon.is_null() {
        return Err(VnCoreError::Failure("ImageList_GetIcon failed".to_owned()));
    }
    Ok(icon as isize)
}

/// Calls `ExtractIconExW` for a single icon index, returning raw `HICON`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn extract_icon_raw(
    path_nul: &[u16],
    icon_index: i32,
    small_icon: bool,
) -> Result<isize, VnCoreError> {
    let body = strip_nul(path_nul)?;
    if !can_probe_local_filesystem_path_u16(body) || shortcut_kind_u16(body).is_some() {
        return Err(VnCoreError::InvalidArg("unsafe extract icon path"));
    }
    let mut large_icon: HICON = std::ptr::null_mut();
    let mut small_handle: HICON = std::ptr::null_mut();
    let (p_large, p_small) = if small_icon {
        (std::ptr::null_mut(), &raw mut small_handle)
    } else {
        (&raw mut large_icon, std::ptr::null_mut())
    };
    // SAFETY: `path_nul` is NUL-terminated UTF-16; output pointers target stack locals.
    let count = unsafe { ExtractIconExW(path_nul.as_ptr(), icon_index, p_large, p_small, 1) };
    let icon = if small_icon { small_handle } else { large_icon };
    if count == 0 || icon.is_null() {
        return Err(VnCoreError::Failure("ExtractIconExW failed".to_owned()));
    }
    Ok(icon as isize)
}

/// Calls `IShellItemImageFactory::GetImage` and returns raw `HBITMAP`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn get_thumbnail_bitmap_raw(
    path_nul: &[u16],
    size: i32,
    flags: u32,
) -> Result<isize, VnCoreError> {
    if size <= 0 {
        return Err(VnCoreError::InvalidArg("invalid thumbnail arguments"));
    }
    let body = strip_nul(path_nul)?;
    let is_local = can_probe_local_filesystem_path_u16(body);
    if !is_local && !is_safe_apps_folder_u16(body) {
        return Err(VnCoreError::InvalidArg("unsafe thumbnail path"));
    }
    if is_local && unsafe_shortcut_ext_nul(body).is_some() {
        return Err(VnCoreError::InvalidArg("unsafe shortcut target"));
    }
    let _com = ComScope::enter();
    // SAFETY: `path_nul` is NUL-terminated UTF-16; COM handles factory refcounting cleanly.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR::from_raw(path_nul.as_ptr()), None) }
            .map_err(|_| VnCoreError::Failure("SHCreateItemFromParsingName failed".to_owned()))?;
    // SAFETY: `factory` is a valid COM interface pointer for `GetImage`.
    let bitmap =
        unsafe { factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF(flags.cast_signed())) }
            .map_err(|_| {
                VnCoreError::Failure("IShellItemImageFactory::GetImage failed".to_owned())
            })?;
    if bitmap.is_invalid() {
        return Err(VnCoreError::Failure(
            "GetImage returned null bitmap".to_owned(),
        ));
    }
    Ok(bitmap.0 as isize)
}

fn checked_bgra8_byte_len(width: i32, height: i32) -> Result<usize, VnCoreError> {
    usize::try_from(width)
        .ok()
        .and_then(|w| {
            usize::try_from(height)
                .ok()
                .and_then(|h| w.checked_mul(h)?.checked_mul(4))
        })
        .ok_or(VnCoreError::InvalidArg("icon/bitmap dimensions overflow"))
}

fn render_hicon_to_dib(
    target: (HDC, HBITMAP, *mut c_void),
    hicon: HICON,
    dims: (i32, i32, usize),
) -> Result<Vec<u8>, VnCoreError> {
    let (dc, dib, bits_ptr) = target;
    let (width, height, byte_len) = dims;
    // SAFETY: Select DIB, zero pixels, render icon with `DrawIconEx`, then restore previous object.
    unsafe {
        std::ptr::write_bytes(bits_ptr.cast::<u8>(), 0, byte_len);
        let prev: HGDIOBJ = SelectObject(dc, dib.cast());
        let ok = DrawIconEx(
            dc,
            0,
            0,
            hicon,
            width,
            height,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
        let _ = SelectObject(dc, prev);
        if ok == 0 {
            return Err(VnCoreError::Failure("DrawIconEx failed".to_owned()));
        }
        Ok(std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len).to_vec())
    }
}

fn decode_hicon_bgra8(hicon: HICON) -> Result<(i32, i32, Vec<u8>), VnCoreError> {
    let mut icon_info = ICONINFO::default();
    // SAFETY: `hicon` is an active owned `HICON`; `GetIconInfo` populates new bitmap handles.
    if unsafe { GetIconInfo(hicon, &raw mut icon_info) } == 0 {
        return Err(VnCoreError::Failure("GetIconInfo failed".to_owned()));
    }
    let color_bmp = OwnedHbitmap(icon_info.hbmColor);
    let mask_bmp = OwnedHbitmap(icon_info.hbmMask);
    let (width, height) = read_icon_dimensions(color_bmp.0, mask_bmp.0);
    let byte_len = checked_bgra8_byte_len(width, height)?;
    let dc = OwnedMemoryDc::create()?;
    let bmi = top_down_bmi(width, height);
    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: Creates a 32bpp top-down DIB section matching `(width, height)`.
    let dib = unsafe {
        CreateDIBSection(
            dc.0,
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits_ptr,
            std::ptr::null_mut(),
            0,
        )
    };
    if dib.is_null() || bits_ptr.is_null() {
        return Err(VnCoreError::Failure("CreateDIBSection failed".to_owned()));
    }
    let _owned_dib = OwnedHbitmap(dib);
    let pixels = render_hicon_to_dib((dc.0, dib, bits_ptr), hicon, (width, height, byte_len))?;
    Ok((width, height, pixels))
}

fn read_icon_dimensions(color: HBITMAP, mask: HBITMAP) -> (i32, i32) {
    let mut bm = BITMAP::default();
    let size = i32::try_from(std::mem::size_of::<BITMAP>()).unwrap_or(32);
    if !color.is_null() {
        // SAFETY: `color` is a valid `HBITMAP` and `bm` is stack storage.
        if unsafe { GetObjectW(color.cast(), size, (&raw mut bm).cast()) } > 0
            && bm.bmWidth > 0
            && bm.bmHeight != 0
        {
            return (bm.bmWidth, bm.bmHeight.abs());
        }
    }
    if !mask.is_null() {
        // SAFETY: `mask` is a valid monochrome `HBITMAP` (height is 2x icon height when no color bmp).
        if unsafe { GetObjectW(mask.cast(), size, (&raw mut bm).cast()) } > 0 && bm.bmWidth > 0 {
            let h = (bm.bmHeight.abs() / 2).max(1);
            return (bm.bmWidth, h);
        }
    }
    (32, 32)
}

fn decode_hbitmap_bgra8(hbitmap: HBITMAP) -> Result<(i32, i32, Vec<u8>), VnCoreError> {
    let mut bm = BITMAP::default();
    let bm_size = i32::try_from(std::mem::size_of::<BITMAP>()).unwrap_or(32);
    // SAFETY: `hbitmap` is a valid owned `HBITMAP`.
    if unsafe { GetObjectW(hbitmap.cast(), bm_size, (&raw mut bm).cast()) } == 0 {
        return Err(VnCoreError::Failure(
            "GetObjectW(HBITMAP) failed".to_owned(),
        ));
    }
    let (width, height) = (bm.bmWidth, bm.bmHeight.abs());
    if width <= 0 || height <= 0 {
        return Err(VnCoreError::Failure("empty HBITMAP".to_owned()));
    }
    let byte_len = checked_bgra8_byte_len(width, height)?;
    let dc = OwnedMemoryDc::create()?;
    let mut bmi = top_down_bmi(width, height);
    let mut out = vec![0u8; byte_len];
    // SAFETY: `out` is allocated with exact `width * height * 4` bytes for 32bpp `BI_RGB` top-down DIB.
    let copied = unsafe {
        GetDIBits(
            dc.0,
            hbitmap,
            0,
            height.cast_unsigned(),
            out.as_mut_ptr().cast(),
            &raw mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if copied == 0 {
        return Err(VnCoreError::Failure("GetDIBits failed".to_owned()));
    }
    Ok((width, height, out))
}

fn top_down_bmi(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD::default(); 1],
    }
}

fn generic_shortcut_icon_bgra8(ext_nul: &[u16]) -> Result<(i32, i32, Vec<u8>), VnCoreError> {
    let raw = get_file_info_icon_raw(
        ext_nul,
        FILE_ATTRIBUTE_NORMAL,
        SHGFI_USEFILEATTRIBUTES | SHGFI_LARGEICON,
    )?;
    let icon = OwnedHicon(raw as HICON);
    decode_hicon_bgra8(icon.0)
}

/// Extracts and decodes an icon (`kind 0..=2`) or thumbnail (`kind == 3`) into top-down BGRA8 bytes.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
pub fn extract_icon_or_thumbnail_bgra8(
    path_utf8: &str,
    kind: u32,
    size_or_index: i32,
    flags: u32,
) -> Result<(i32, i32, Vec<u8>), VnCoreError> {
    let wide = to_wide_null(path_utf8)?;
    let body = strip_nul(&wide)?;
    if kind == 3
        && can_probe_local_filesystem_path_u16(body)
        && let Some(ext_nul) = unsafe_shortcut_ext_nul(body)
    {
        return generic_shortcut_icon_bgra8(ext_nul);
    }
    match kind {
        0 => {
            let raw = get_file_info_icon_raw(&wide, 0, flags)?;
            let icon = OwnedHicon(raw as HICON);
            decode_hicon_bgra8(icon.0)
        }
        1 => {
            let raw = get_base_icon_raw(&wide, size_or_index != 0)?;
            let icon = OwnedHicon(raw as HICON);
            decode_hicon_bgra8(icon.0)
        }
        2 => {
            let raw = extract_icon_raw(&wide, size_or_index, flags != 0)?;
            let icon = OwnedHicon(raw as HICON);
            decode_hicon_bgra8(icon.0)
        }
        3 => {
            let raw = get_thumbnail_bitmap_raw(&wide, size_or_index, flags)?;
            let bmp = OwnedHbitmap(raw as HBITMAP);
            decode_hbitmap_bgra8(bmp.0)
        }
        _ => Err(VnCoreError::InvalidArg("unsupported shell icon kind")),
    }
}

const MAX_MSC_FILE_BYTES: u64 = 1024 * 1024;

static ICON_SLOT_CACHE: Mutex<Option<IconSlotCache>> = Mutex::new(None);

/// Executes `f` against the process-wide [`IconSlotCache`].
pub fn with_icon_slot_cache<R>(f: impl FnOnce(&mut IconSlotCache) -> R) -> R {
    let mut guard = ICON_SLOT_CACHE.lock();
    let cache = guard.get_or_insert_with(IconSlotCache::new);
    f(cache)
}

fn expand_percent_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty()
                && let Ok(val) = std::env::var(var_name)
            {
                out.push_str(&val);
            } else {
                out.push('%');
                out.push_str(var_name);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            out.push_str(after);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn system32_dir() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    format!("{}\\System32", root.trim_end_matches(['\\', '/']))
}

fn fallback_mmc_target() -> Option<(String, i32)> {
    let mmc = format!("{}\\mmc.exe", system32_dir());
    (can_probe_local_filesystem_path(&mmc) && Path::new(&mmc).is_file()).then_some((mmc, 0))
}

fn read_valid_msc_xml(msc_path: &str) -> Option<String> {
    if !can_probe_local_filesystem_path(msc_path) {
        return None;
    }
    let ext = Path::new(msc_path)
        .extension()
        .and_then(|s| s.to_str())
        .map_or_default(|s| format!(".{s}"));
    if !classify_file_icon_extension(&ext).is_msc() {
        return None;
    }
    let meta = fs::metadata(msc_path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_MSC_FILE_BYTES {
        return None;
    }
    let xml = fs::read_to_string(msc_path).ok()?;
    is_safe_msc_xml_text(&xml).then_some(xml)
}

/// Resolves the target executable/DLL path and icon index for a local `.msc` console document.
#[must_use]
pub fn resolve_msc_icon_target(msc_path: &str) -> Option<(String, i32)> {
    let xml = read_valid_msc_xml(msc_path)?;
    let parsed = parse_msc_icon_xml(&xml);
    if !parsed.matched {
        return fallback_mmc_target();
    }
    let start = parsed.file_start as usize;
    let end = start.saturating_add(parsed.file_len as usize);
    let expanded = expand_percent_env_vars(xml.get(start..end)?.trim());
    if !can_probe_local_filesystem_path(&expanded) {
        return None;
    }
    if Path::new(&expanded).is_file() {
        return Some((expanded, parsed.index));
    }
    let file_name = Path::new(&expanded).file_name()?.to_str()?;
    let sys_candidate = format!("{}\\{file_name}", system32_dir());
    if !can_probe_local_filesystem_path(&sys_candidate) {
        return None;
    }
    if Path::new(&sys_candidate).is_file() {
        Some((sys_candidate, parsed.index))
    } else {
        fallback_mmc_target()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_u16_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[test]
    fn shell_icon_entry_points_block_unc_and_http_paths() {
        for bad in [
            r"\\evil-server\share\file.exe",
            "//evil-server/share/file.exe",
            "https://example.com/icon.ico",
            "file://evil-server/share/a.png",
            r"relative\path.exe",
        ] {
            let wide = to_u16_nul(bad);
            assert!(get_file_info_icon_raw(&wide, 0, SHGFI_LARGEICON).is_err());
            assert!(get_file_info_icon_raw(&wide, 0, SHGFI_USEFILEATTRIBUTES).is_err());
            assert!(get_base_icon_raw(&wide, false).is_err());
            assert!(extract_icon_raw(&wide, 0, false).is_err());
            assert!(get_thumbnail_bitmap_raw(&wide, 64, 0).is_err());
        }
    }

    #[test]
    fn extension_token_and_apps_folder_guards_work() {
        assert!(is_safe_extension_token_u16(&to_u16_nul(".png")[..4]));
        assert!(!is_safe_extension_token_u16(&to_u16_nul(r"..\png")[..6]));
        assert!(is_safe_apps_folder_u16(
            &to_u16_nul(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")[..61]
        ));
        assert!(!is_safe_apps_folder_u16(
            &to_u16_nul(r"shell:AppsFolder\..\evil")[..24]
        ));
    }

    #[test]
    fn shortcut_remote_ref_scan_detects_ascii_and_utf16le_refs() {
        assert!(bytes_contain_remote_ref(
            b"[InternetShortcut]\r\nURL=https://example.com/\r\nIconFile=\\\\10.0.0.1\\share\\a.ico\r\n"
        ));
        assert!(bytes_contain_remote_ref(
            b"[InternetShortcut]\r\nURL=FILE://server/share/doc.pdf\r\n"
        ));
        let utf16_unc: Vec<u8> = r"\\attacker\share\icon.ico"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(bytes_contain_remote_ref(&utf16_unc));
        assert!(!bytes_contain_remote_ref(br"C:\Program Files\App\app.exe"));
    }
}
