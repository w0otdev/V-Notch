//! Shared Win32 window icon, bounded 256-slot shell icon cache, alpha crop, and RGBA icon drawing.
use crate::canvas::{Target, pixel_bound};
use crate::render::byte;
use image::RgbaImage;
use parking_lot::Mutex;
use std::ffi::c_void;
use std::path::Path;
use std::ptr;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use vnotch_core::platform::{
    IconSlotCache, MAX_ICON_CACHE_SLOTS, can_probe_local_filesystem_path,
    classify_file_icon_extension,
};
use vnotch_rust::sys::m04::shell_icons::{
    extract_icon_or_thumbnail_bgra8, resolve_msc_icon_target,
};
use windows_sys::Win32::UI::Shell::{SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, LR_DEFAULTCOLOR, SendMessageW,
};

const LOGO: &[u8] = include_bytes!("../../../../Assets/icons/logo.ico");
const WM_SETICON_MSG: u32 = 0x0080;
const ICON_SMALL_SLOT: usize = 0;
const ICON_BIG_SLOT: usize = 1;
const KIND_FILE_INFO: u32 = 0;
const KIND_BASE_ICON: u32 = 1;
const KIND_EXTRACT_ICON: u32 = 2;
const KIND_THUMBNAIL: u32 = 3;
const SIIGBF_ICONONLY: u32 = 4;
const CACHE_KIND_FILE: u32 = 0;
const CACHE_KIND_APP_SMALL: u32 = 1;
const CACHE_KIND_APP_LARGE: u32 = 2;
const CACHE_KIND_EXT_SMALL: u32 = 3;
const CACHE_KIND_EXT_LARGE: u32 = 4;
const ICON_CROP_ALPHA_THRESHOLD: u8 = 8;
const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;
const IDLE_MAX_ICON_EDGE: u32 = 64;
const IDLE_MAX_ENTRIES: usize = 12;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ExpandEnvironmentStringsW(lpsrc: *const u16, lpdst: *mut u16, nsize: u32) -> u32;
}

struct WindowIcons {
    small: isize,
    big: isize,
}

static WINDOW_ICONS: OnceLock<WindowIcons> = OnceLock::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();
static CACHE: Mutex<Option<SlotStore>> = Mutex::new(None);

enum CacheHit {
    Hit(Option<Arc<RgbaImage>>),
    Miss,
}

struct SlotStore {
    index: IconSlotCache,
    images: Vec<Option<Arc<RgbaImage>>>,
    stamps: Vec<u64>,
    clock: u64,
    total_bytes: usize,
}

impl SlotStore {
    fn new() -> Self {
        Self {
            index: IconSlotCache::new(),
            images: vec![None; MAX_ICON_CACHE_SLOTS],
            stamps: vec![0; MAX_ICON_CACHE_SLOTS],
            clock: 0,
            total_bytes: 0,
        }
    }

    fn next_stamp(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn clear_slot(&mut self, idx: usize) {
        if let Some(prev) = self.images.get_mut(idx).and_then(Option::take) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.as_raw().len());
        }
        if let Some(stamp) = self.stamps.get_mut(idx) {
            *stamp = 0;
        }
    }

    fn set_slot(&mut self, idx: usize, image: Option<Arc<RgbaImage>>) {
        self.clear_slot(idx);
        let Some(img) = image else {
            return;
        };
        let bytes = img.as_raw().len();
        let stamp = self.next_stamp();
        if let Some(cell) = self.images.get_mut(idx) {
            *cell = Some(img);
            self.total_bytes = self.total_bytes.saturating_add(bytes);
        }
        if let Some(cell) = self.stamps.get_mut(idx) {
            *cell = stamp;
        }
        self.enforce_byte_budget(idx);
    }

    fn enforce_byte_budget(&mut self, keep_idx: usize) {
        while self.total_bytes > MAX_CACHE_BYTES {
            let victim = self
                .images
                .iter()
                .enumerate()
                .filter(|(i, img)| *i != keep_idx && img.is_some())
                .min_by_key(|(i, _)| self.stamps[*i])
                .map(|(i, _)| i);
            let Some(victim) = victim else {
                break;
            };
            self.clear_slot(victim);
        }
    }

    fn evict_excess(&mut self, cap: usize) {
        let mut live: Vec<(u64, usize)> = self
            .images
            .iter()
            .enumerate()
            .filter_map(|(i, img)| img.is_some().then_some((self.stamps[i], i)))
            .collect();
        if live.len() <= cap {
            return;
        }
        live.sort_unstable_by_key(|&(stamp, _)| stamp);
        for &(_, idx) in &live[..live.len() - cap] {
            self.clear_slot(idx);
        }
    }

    fn trim_idle(&mut self, max_keep: usize) {
        let cap = max_keep.min(IDLE_MAX_ENTRIES);
        for idx in 0..self.images.len() {
            if let Some(img) = &self.images[idx]
                && (img.width() > IDLE_MAX_ICON_EDGE || img.height() > IDLE_MAX_ICON_EDGE)
            {
                self.clear_slot(idx);
            }
        }
        self.evict_excess(cap);
        let live_mask = self.index.trim(cap, now_ms());
        if live_mask != [0; 4] {
            for idx in 0..self.images.len() {
                if self.images[idx].is_some() && (live_mask[idx / 64] & (1_u64 << (idx % 64))) == 0
                {
                    self.clear_slot(idx);
                }
            }
        }
        self.images.shrink_to_fit();
        self.stamps.shrink_to_fit();
    }

    fn is_empty(&self) -> bool {
        self.total_bytes == 0 && self.images.iter().all(Option::is_none)
    }
}

fn now_ms() -> i64 {
    i64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn ico_payload() -> Option<&'static [u8]> {
    let entry = LOGO.get(14..22)?;
    let count = usize::try_from(u32::from_le_bytes(entry[..4].try_into().ok()?)).ok()?;
    let offset = usize::try_from(u32::from_le_bytes(entry[4..].try_into().ok()?)).ok()?;
    LOGO.get(offset..offset.saturating_add(count))
}

fn create_hicon(bits: &[u8], size: i32) -> isize {
    let Ok(len) = u32::try_from(bits.len()) else {
        return 0;
    };
    // SAFETY: `bits` is a static RT_ICON DIB slice valid for this synchronous Win32 call.
    // The returned HICON is cached process-wide for `WM_SETICON` across owned windows.
    let mut handle = unsafe {
        CreateIconFromResourceEx(
            bits.as_ptr(),
            len,
            1,
            0x0003_0000,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    };
    if handle.is_null() && size != 0 {
        // SAFETY: Fallback to native ICO dimensions using the same validated RT_ICON slice.
        handle = unsafe {
            CreateIconFromResourceEx(bits.as_ptr(), len, 1, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR)
        };
    }
    handle as isize
}

fn window_icons() -> &'static WindowIcons {
    WINDOW_ICONS.get_or_init(|| {
        let Some(bits) = ico_payload() else {
            return WindowIcons { small: 0, big: 0 };
        };
        WindowIcons {
            small: create_hicon(bits, 16),
            big: create_hicon(bits, 32),
        }
    })
}

/// Applies the cached small and large V-Notch window icons to `hwnd` via `WM_SETICON`.
pub(crate) fn apply_window_icon(hwnd: *mut c_void) {
    if hwnd.is_null() {
        return;
    }
    let icons = window_icons();
    if icons.small != 0 {
        // SAFETY: `hwnd` is a non-null window handle and `icons.small` is a live process HICON.
        unsafe { SendMessageW(hwnd, WM_SETICON_MSG, ICON_SMALL_SLOT, icons.small) };
    }
    if icons.big != 0 {
        // SAFETY: `hwnd` is a non-null window handle and `icons.big` is a live process HICON.
        unsafe { SendMessageW(hwnd, WM_SETICON_MSG, ICON_BIG_SLOT, icons.big) };
    }
}

fn cache_lookup(kind: u32, key: &str) -> CacheHit {
    let mut guard = CACHE.lock();
    let store = guard.get_or_insert_with(SlotStore::new);
    let slot = store.index.lookup(kind, key, now_ms());
    if slot == -2 {
        return CacheHit::Hit(None);
    }
    if let Ok(idx) = usize::try_from(slot)
        && let Some(image) = store.images.get(idx).and_then(Option::as_ref).cloned()
    {
        let stamp = store.next_stamp();
        if let Some(cell) = store.stamps.get_mut(idx) {
            *cell = stamp;
        }
        return CacheHit::Hit(Some(image));
    }
    CacheHit::Miss
}

fn cache_store(kind: u32, key: &str, value: Option<Arc<RgbaImage>>) -> Option<Arc<RgbaImage>> {
    let mut guard = CACHE.lock();
    let store = guard.get_or_insert_with(SlotStore::new);
    let tick = now_ms();
    if let Some(image) = value {
        let slot = store.index.store_positive(kind, key, tick);
        if let Ok(idx) = usize::try_from(slot) {
            store.set_slot(idx, Some(Arc::clone(&image)));
        }
        return Some(image);
    }
    let slot = store.index.store_negative(kind, key, tick);
    if let Ok(idx) = usize::try_from(slot) {
        store.set_slot(idx, None);
    }
    None
}

/// Drops oversized thumbnails (`>64 px`) and trims idle shell icon entries to at most `min(max_keep, 12)` hot icons.
pub(crate) fn trim_idle(max_keep: usize) {
    let mut guard = CACHE.lock();
    if let Some(store) = guard.as_mut() {
        store.trim_idle(max_keep);
        if store.is_empty() {
            *guard = None;
        }
    }
}

fn cached_extract_arc(
    kind: u32,
    key: &str,
    extract: impl FnOnce() -> Option<RgbaImage>,
) -> Option<Arc<RgbaImage>> {
    match cache_lookup(kind, key) {
        CacheHit::Hit(hit) => hit,
        CacheHit::Miss => cache_store(kind, key, extract().map(Arc::new)),
    }
}

fn expand_env_vars(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_owned();
    }
    let wide: Vec<u16> = raw.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated UTF-16; passing null destination queries required length.
    let needed = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return raw.to_owned();
    }
    let Ok(cap) = usize::try_from(needed) else {
        return raw.to_owned();
    };
    let mut buf = vec![0u16; cap];
    // SAFETY: `buf` has `needed` writable UTF-16 code units and `wide` is NUL-terminated.
    let written = unsafe { ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), needed) };
    if written == 0 || written > needed {
        return raw.to_owned();
    }
    let len = usize::try_from(written.saturating_sub(1)).unwrap_or(0);
    let end = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
    String::from_utf16_lossy(&buf[..end])
}

fn bgra_to_rgba(width: i32, height: i32, mut bgra: Vec<u8>) -> Option<RgbaImage> {
    let w = u32::try_from(width).ok()?;
    let h = u32::try_from(height).ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    let mut any_alpha = false;
    let mut any_rgb = false;
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        any_alpha |= px[3] != 0;
        any_rgb |= (px[0] | px[1] | px[2]) != 0;
    }
    if !any_alpha {
        if !any_rgb {
            return None;
        }
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    RgbaImage::from_raw(w, h, bgra)
}

fn extract_shell(path: &str, kind: u32, size_or_index: i32, flags: u32) -> Option<RgbaImage> {
    extract_icon_or_thumbnail_bgra8(path, kind, size_or_index, flags)
        .ok()
        .and_then(|(w, h, bgra)| bgra_to_rgba(w, h, bgra))
}

const fn size_flag(small: bool) -> u32 {
    if small {
        SHGFI_SMALLICON
    } else {
        SHGFI_LARGEICON
    }
}

fn path_ext_dot(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map_or_default(|s| format!(".{s}"))
}

fn parse_resource_spec(spec: &str) -> Option<(&str, i32)> {
    let (left, idx_str) = spec.rsplit_once(',')?;
    let index = idx_str.trim().parse::<i32>().ok()?;
    let target = left.trim().trim_matches('"');
    (!target.is_empty()).then_some((target, index))
}

fn extract_app_uncached(raw: &str, small: bool) -> Option<RgbaImage> {
    let expanded = expand_env_vars(raw);
    let trimmed = expanded.trim();
    let spec = trimmed.strip_prefix('@').unwrap_or(trimmed).trim();
    if let Some((target, index)) = parse_resource_spec(spec) {
        if !can_probe_local_filesystem_path(target) || !Path::new(target).is_file() {
            return None;
        }
        return extract_shell(target, KIND_EXTRACT_ICON, index, u32::from(small));
    }
    let path = spec.trim_matches('"');
    if !can_probe_local_filesystem_path(path) || !Path::new(path).is_file() {
        return None;
    }
    let ext = path_ext_dot(path);
    let flags = classify_file_icon_extension(&ext);
    if flags.is_msc()
        && let Some((target, idx)) = resolve_msc_icon_target(path)
        && let Some(image) = extract_shell(&target, KIND_EXTRACT_ICON, idx, u32::from(small))
    {
        return Some(image);
    }
    if flags.is_lnk() {
        return extract_shell(path, KIND_BASE_ICON, i32::from(small), 0)
            .or_else(|| extract_shell(path, KIND_FILE_INFO, 0, size_flag(small)));
    }
    extract_shell(path, KIND_FILE_INFO, 0, size_flag(small))
        .or_else(|| extract_shell(path, KIND_EXTRACT_ICON, 0, u32::from(small)))
}

/// Extracts and caches a shared Windows application icon from an executable, shortcut, `.msc`, or `path,index` spec.
pub(crate) fn extract_app_icon_arc(path_or_res: &str, small: bool) -> Option<Arc<RgbaImage>> {
    let trimmed = path_or_res.trim();
    if trimmed.is_empty() {
        return None;
    }
    let kind = if small {
        CACHE_KIND_APP_SMALL
    } else {
        CACHE_KIND_APP_LARGE
    };
    cached_extract_arc(kind, trimmed, || extract_app_uncached(trimmed, small))
}

/// Extracts and caches a Windows application icon from an executable, shortcut, `.msc`, or `path,index` spec.
pub(crate) fn extract_app_icon_rgba(path_or_res: &str, small: bool) -> Option<RgbaImage> {
    extract_app_icon_arc(path_or_res, small).map(Arc::unwrap_or_clone)
}

fn extract_existing_file_uncached(path: &str, small: bool) -> Option<RgbaImage> {
    let p = Path::new(path);
    if p.is_dir() {
        return extract_shell(path, KIND_THUMBNAIL, 128, 0)
            .or_else(|| extract_shell(path, KIND_FILE_INFO, 0, size_flag(small)));
    }
    if !p.is_file() {
        return None;
    }
    let ext = path_ext_dot(path);
    let flags = classify_file_icon_extension(&ext);
    if (flags.is_image() || flags.is_video())
        && let Some(thumb) = extract_shell(path, KIND_THUMBNAIL, 64, 0)
    {
        return Some(thumb);
    }
    if flags.is_exe_or_lnk()
        && let Some(icon) = extract_app_icon_rgba(path, small)
    {
        return Some(icon);
    }
    if flags.is_msc()
        && let Some((target, idx)) = resolve_msc_icon_target(path)
        && let Some(icon) = extract_shell(&target, KIND_EXTRACT_ICON, idx, u32::from(small))
    {
        return Some(icon);
    }
    extract_shell(path, KIND_FILE_INFO, 0, size_flag(small))
}

fn sanitize_extension(extension: &str, file_path: &str) -> Option<String> {
    let raw = if extension.trim().is_empty() {
        path_ext_dot(file_path)
    } else {
        extension.trim().to_owned()
    };
    let normalized = if raw.starts_with('.') {
        raw
    } else {
        format!(".{raw}")
    };
    if !(2..=32).contains(&normalized.len()) || normalized.contains("..") {
        return None;
    }
    let valid = normalized[1..]
        .chars()
        .all(|c| c >= '!' && !matches!(c, '\\' | '/' | ':' | '\0'));
    valid.then_some(normalized)
}

/// Extracts and caches a shared Windows shell icon/thumbnail for a local file path or fallback extension.
pub(crate) fn extract_file_or_ext_icon_arc(
    file_path: &str,
    extension: &str,
    small: bool,
) -> Option<Arc<RgbaImage>> {
    let trimmed = file_path.trim();
    if !trimmed.is_empty() && can_probe_local_filesystem_path(trimmed) {
        let key = if small {
            format!("s:{trimmed}")
        } else {
            format!("l:{trimmed}")
        };
        if let Some(image) = cached_extract_arc(CACHE_KIND_FILE, &key, || {
            extract_existing_file_uncached(trimmed, small)
        }) {
            return Some(image);
        }
    }
    let normalized = sanitize_extension(extension, trimmed)?;
    let kind = if small {
        CACHE_KIND_EXT_SMALL
    } else {
        CACHE_KIND_EXT_LARGE
    };
    let flags = size_flag(small) | SHGFI_USEFILEATTRIBUTES;
    cached_extract_arc(kind, &normalized, || {
        extract_shell(&normalized, KIND_FILE_INFO, 0, flags)
    })
}

/// Extracts and caches a Windows shell icon/thumbnail for a local file path or fallback extension.
pub(crate) fn extract_file_or_ext_icon_rgba(
    file_path: &str,
    extension: &str,
    small: bool,
) -> Option<RgbaImage> {
    extract_file_or_ext_icon_arc(file_path, extension, small).map(Arc::unwrap_or_clone)
}

/// Extracts a packaged/registered app icon via `shell:AppsFolder\<app_id>` (`IShellItemImageFactory`).
pub(crate) fn extract_registered_app_icon_rgba(app_id: &str, size: i32) -> Option<RgbaImage> {
    let trimmed = app_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| c < ' ' || matches!(c, '\\' | '/' | ':' | '\0'))
    {
        return None;
    }
    let uri = format!("shell:AppsFolder\\{trimmed}");
    extract_shell(&uri, KIND_THUMBNAIL, size, SIIGBF_ICONONLY)
}

/// Trims transparent icon margins using `vnotch_core` opaque bounds (`4%` breathing room).
pub(crate) fn crop_icon_padding(image: RgbaImage) -> RgbaImage {
    let (Ok(w), Ok(h)) = (i32::try_from(image.width()), i32::try_from(image.height())) else {
        return image;
    };
    let Some(stride) = w.checked_mul(4) else {
        return image;
    };
    let Ok(bounds) = vnotch_core::imaging::artwork::icon_crop_bounds(
        image.as_raw(),
        [w, h, stride],
        ICON_CROP_ALPHA_THRESHOLD,
    ) else {
        return image;
    };
    if !bounds.has_opaque || !bounds.should_crop {
        return image;
    }
    let (Ok(x), Ok(y), Ok(cw), Ok(ch)) = (
        u32::try_from(bounds.crop.x),
        u32::try_from(bounds.crop.y),
        u32::try_from(bounds.crop.width),
        u32::try_from(bounds.crop.height),
    ) else {
        return image;
    };
    if cw == 0 || ch == 0 {
        return image;
    }
    image::imageops::crop_imm(&image, x, y, cw, ch).to_image()
}

/// Premultiplied bilinear RGBA sampler in normalized `[0.0, 1.0]` UV coordinates.
pub(crate) fn sample_rgba_bilinear(icon: &RgbaImage, u: f64, v: f64) -> ([u8; 3], f64) {
    let (max_x, max_y) = (
        icon.width().saturating_sub(1),
        icon.height().saturating_sub(1),
    );
    let fx = (u * f64::from(icon.width()) - 0.5).clamp(0.0, f64::from(max_x));
    let fy = (v * f64::from(icon.height()) - 0.5).clamp(0.0, f64::from(max_y));
    let (x0, y0) = (
        pixel_bound(fx.floor()).min(max_x),
        pixel_bound(fy.floor()).min(max_y),
    );
    let (x1, y1) = ((x0 + 1).min(max_x), (y0 + 1).min(max_y));
    let (wx, wy) = (fx - f64::from(x0), fy - f64::from(y0));
    let samples = [
        (icon.get_pixel(x0, y0).0, (1.0 - wx) * (1.0 - wy)),
        (icon.get_pixel(x1, y0).0, wx * (1.0 - wy)),
        (icon.get_pixel(x0, y1).0, (1.0 - wx) * wy),
        (icon.get_pixel(x1, y1).0, wx * wy),
    ];
    let (mut rgb, mut alpha) = ([0.0; 3], 0.0);
    for ([r, g, b, a], weight) in samples {
        let pa = (f64::from(a) / 255.0) * weight;
        alpha += pa;
        rgb = [
            rgb[0] + f64::from(r) * pa,
            rgb[1] + f64::from(g) * pa,
            rgb[2] + f64::from(b) * pa,
        ];
    }
    if alpha <= 1e-6 {
        return ([0; 3], 0.0);
    }
    (rgb.map(|c| byte(c / alpha)), alpha.clamp(0.0, 1.0))
}

fn icon_pixel_bounds(
    target: &Target<'_>,
    (left, top): (f64, f64),
    (extent_x, extent_y): (f64, f64),
) -> (u32, u32, u32, u32) {
    let x0 = pixel_bound(left.floor()).max(target.clip.left);
    let x1 = pixel_bound((left + extent_x).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound(top.floor()).max(target.clip.top);
    let y1 = pixel_bound((top + extent_y).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (x0, x1, y0, y1)
}

/// Blends an `RgbaImage` icon into `target` within `rect = [x, y, width, height]` DIPs at `alpha`.
pub(crate) fn draw_icon_rgba(
    target: &mut Target<'_>,
    icon: &RgbaImage,
    rect: [f64; 4],
    alpha: f64,
) {
    let ([box_x, box_y, box_w, box_h], fade) = (rect, alpha.clamp(0.0, 1.0));
    if fade <= 0.0 || target.opacity <= 0.0 || box_w <= 0.0 || box_h <= 0.0 || icon.is_empty() {
        return;
    }
    let (left, top) = (
        (target.origin.0 + box_x) * target.scale,
        (target.origin.1 + box_y) * target.scale,
    );
    let (extent_x, extent_y) = (box_w * target.scale, box_h * target.scale);
    let (x0, x1, y0, y1) = icon_pixel_bounds(target, (left, top), (extent_x, extent_y));
    for row in y0..y1 {
        let v = (f64::from(row) + 0.5 - top) / extent_y;
        if !(0.0..=1.0).contains(&v) {
            continue;
        }
        for col in x0..x1 {
            let u = (f64::from(col) + 0.5 - left) / extent_x;
            if (0.0..=1.0).contains(&u) {
                let (rgb, cov) = sample_rgba_bilinear(icon, u, v);
                if cov > 0.0 {
                    target.blend((col, row), rgb, cov * fade);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_icon_extraction_returns_colored_rgba_pixels() {
        let icon = extract_app_icon_rgba(r"C:\Windows\explorer.exe", true).unwrap();
        assert!(icon.width() > 0 && icon.height() > 0);
        let has_color = icon
            .pixels()
            .any(|p| p[3] > 32 && (p[0] != p[1] || p[1] != p[2]));
        assert!(has_color, "explorer.exe icon must contain colored pixels");
        let cached = extract_app_icon_rgba(r"C:\Windows\explorer.exe", true).unwrap();
        assert_eq!(icon, cached);
        assert!(extract_app_icon_rgba(r"C:\DefinitelyMissing\ghost.exe", true).is_none());
    }

    #[test]
    fn crop_icon_padding_trims_large_margins_and_keeps_tight_icons() {
        let mut padded = RgbaImage::new(64, 64);
        for y in 16..48 {
            for x in 16..48 {
                padded.put_pixel(x, y, image::Rgba([20, 120, 240, 255]));
            }
        }
        let cropped = crop_icon_padding(padded);
        assert!(cropped.width() < 64 && cropped.height() < 64);
        assert!(cropped.width() >= 32 && cropped.height() >= 32);

        let mut tight = RgbaImage::new(64, 64);
        for y in 2..62 {
            for x in 2..62 {
                tight.put_pixel(x, y, image::Rgba([20, 120, 240, 255]));
            }
        }
        let kept = crop_icon_padding(tight);
        assert_eq!((kept.width(), kept.height()), (64, 64));
        assert_eq!(
            crop_icon_padding(RgbaImage::new(32, 32)).dimensions(),
            (32, 32)
        );
    }

    #[test]
    fn resource_spec_extension_and_window_icon_handle_edge_cases() {
        apply_window_icon(ptr::null_mut());
        let icons = window_icons();
        assert!(icons.small != 0 && icons.big != 0);
        assert!(extract_app_icon_rgba(r"@%SystemRoot%\System32\shell32.dll,0", true).is_some());
        assert!(extract_file_or_ext_icon_rgba("", ".txt", false).is_some());
        assert!(extract_file_or_ext_icon_rgba("", r"..\bad", false).is_none());
        assert!(extract_file_or_ext_icon_rgba("", "", false).is_none());
    }

    #[test]
    fn arc_icon_cache_hits_share_the_same_allocation() {
        let app_a = extract_app_icon_arc(r"C:\Windows\explorer.exe", true).unwrap();
        let app_b = extract_app_icon_arc(r"C:\Windows\explorer.exe", true).unwrap();
        assert!(Arc::ptr_eq(&app_a, &app_b));
        let ext_a = extract_file_or_ext_icon_arc("", ".txt", false).unwrap();
        let ext_b = extract_file_or_ext_icon_arc("", ".txt", false).unwrap();
        assert!(Arc::ptr_eq(&ext_a, &ext_b));
    }

    #[test]
    fn slot_store_enforces_byte_budget_and_trims_oversized_idle_entries() {
        let mut store = SlotStore::new();
        // Insert 5 images of 512x512 (~1 MiB each): 4 MiB budget must evict oldest entries.
        for idx in 0..5 {
            store.set_slot(idx, Some(Arc::new(RgbaImage::new(512, 512))));
        }
        assert!(store.total_bytes <= MAX_CACHE_BYTES);
        assert!(store.images[0].is_none());
        assert!(store.images[4].is_some());

        // Add small 32x32 icons and verify trim_idle drops >64px entries and bounds count.
        for idx in 10..20 {
            store.set_slot(idx, Some(Arc::new(RgbaImage::new(32, 32))));
        }
        store.trim_idle(4);
        assert!(store.images[4].is_none());
        let remaining = store.images.iter().filter(|slot| slot.is_some()).count();
        assert_eq!(remaining, 4);
        assert!(store.images[19].is_some());
        assert!(store.images[10].is_none());
    }

    #[test]
    fn trim_idle_caps_entries_at_twelve_and_releases_empty_store() {
        let mut store = SlotStore::new();
        for idx in 0_u32..24 {
            let slot = store.index.store_positive(
                CACHE_KIND_APP_SMALL,
                &format!("app-{idx}"),
                i64::from(idx),
            );
            store.set_slot(
                usize::try_from(slot).unwrap(),
                Some(Arc::new(RgbaImage::new(32, 32))),
            );
        }
        store.trim_idle(24);
        let capped = store.images.iter().filter(|slot| slot.is_some()).count();
        assert_eq!(capped, IDLE_MAX_ENTRIES);
        store.trim_idle(0);
        assert!(store.is_empty());
    }
}
