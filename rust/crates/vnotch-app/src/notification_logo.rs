use image::RgbaImage;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use vnotch_core::platform::can_probe_local_filesystem_path;
use vnotch_rust::sys::m05::read_aumid_logo_bytes;

const MAX_CACHED_LOGOS: usize = 32;
const MAX_LOGO_CACHE_BYTES: usize = 2 * 1024 * 1024;
const IDLE_LOGO_CACHE_KEEP: usize = 4;
const MAX_LOGO_EDGE: u32 = 160;
const MAX_START_MENU_LINKS: usize = 2048;
const MAX_START_MENU_DEPTH: u8 = 4;
const MAX_LOGO_FILE_BYTES: u64 = 8 * 1024 * 1024;

type StartMenuLinks = Box<[(Box<str>, Box<str>)]>;

enum LogoLookup {
    Hit(Option<RgbaImage>),
    Miss,
}

#[derive(Default)]
struct LogoCache {
    entries: HashMap<String, (u64, Option<Arc<RgbaImage>>)>,
    clock: u64,
    total_bytes: usize,
}

impl LogoCache {
    fn get(&mut self, key: &str) -> LogoLookup {
        let stamp = self.clock.wrapping_add(1);
        let Some(entry) = self.entries.get_mut(key) else {
            return LogoLookup::Miss;
        };
        self.clock = stamp;
        entry.0 = stamp;
        LogoLookup::Hit(entry.1.as_deref().cloned())
    }

    fn insert(&mut self, key: String, value: Option<RgbaImage>) {
        let arc = value.map(Arc::new);
        let bytes = arc.as_ref().map_or(0, |img| img.as_raw().len());
        if let Some((_, prev)) = self.entries.remove(&key)
            && let Some(img) = prev
        {
            self.total_bytes = self.total_bytes.saturating_sub(img.as_raw().len());
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_CACHED_LOGOS
                || self.total_bytes.saturating_add(bytes) > MAX_LOGO_CACHE_BYTES)
        {
            self.evict_oldest();
        }
        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(key, (self.clock, arc));
    }

    fn evict_oldest(&mut self) {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|(_, (stamp, _))| *stamp)
            .map(|(k, _)| k.clone());
        if let Some(key) = oldest
            && let Some((_, prev)) = self.entries.remove(&key)
            && let Some(img) = prev
        {
            self.total_bytes = self.total_bytes.saturating_sub(img.as_raw().len());
        }
    }

    fn trim_idle(&mut self, max_keep: usize) {
        while self.entries.len() > max_keep {
            self.evict_oldest();
        }
        self.entries.shrink_to_fit();
    }
}

static LOGO_CACHE: Mutex<Option<LogoCache>> = Mutex::new(None);
static START_MENU_LINKS: OnceLock<StartMenuLinks> = OnceLock::new();

fn bound_logo_image(image: RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let max_edge = w.max(h);
    if max_edge <= MAX_LOGO_EDGE {
        return image;
    }
    let scale = f64::from(MAX_LOGO_EDGE) / f64::from(max_edge);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Scaled logo dimensions are positive and strictly bounded by MAX_LOGO_EDGE"
    )]
    let (tw, th) = (
        (f64::from(w) * scale).round().max(1.0) as u32,
        (f64::from(h) * scale).round().max(1.0) as u32,
    );
    image::imageops::resize(&image, tw, th, image::imageops::FilterType::Triangle)
}

fn decode_bounded_image(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok().map(image::DynamicImage::into_rgba8)
}

fn winrt_aumid_logo(app_id: &str) -> Option<RgbaImage> {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    if app_id.trim().is_empty() {
        return None;
    }
    // SAFETY: Only this blocking worker uses this WinRT initialization scope.
    // All WinRT objects created inside `read_aumid_logo_bytes` drop before `RoUninitialize`.
    let bytes = unsafe {
        let init = RoInitialize(RO_INIT_MULTITHREADED);
        let bytes = read_aumid_logo_bytes(app_id);
        if init.is_ok() {
            RoUninitialize();
        }
        bytes
    };
    if bytes.is_empty() {
        return None;
    }
    decode_bounded_image(&bytes)
}

fn direct_file_logo(path: &str) -> Option<RgbaImage> {
    const ARTWORK_EXTS: [&str; 6] = ["png", "ico", "jpg", "jpeg", "webp", "bmp"];
    let trimmed = path.trim().trim_matches('"');
    if !can_probe_local_filesystem_path(trimmed) || !Path::new(trimmed).is_file() {
        return None;
    }
    let ext = Path::new(trimmed)
        .extension()
        .and_then(std::ffi::OsStr::to_str);
    let is_artwork = ext.is_some_and(|e| ARTWORK_EXTS.iter().any(|k| e.eq_ignore_ascii_case(k)));
    if is_artwork
        && let Ok(meta) = std::fs::metadata(trimmed)
        && meta.len() > 0
        && meta.len() <= MAX_LOGO_FILE_BYTES
        && let Ok(bytes) = std::fs::read(trimmed)
        && let Some(image) = decode_bounded_image(&bytes)
    {
        return Some(image);
    }
    crate::shell_icon_cache::extract_app_icon_rgba(trimmed, false)
}

fn normalize_match_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["ProgramData", "APPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let dir = PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            if dir.is_dir() {
                roots.push(dir);
            }
        }
    }
    roots
}

fn push_lnk_if_matching(path: &Path, out: &mut Vec<(Box<str>, Box<str>)>) {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    {
        return;
    }
    if let Some(stem) = path.file_stem().and_then(std::ffi::OsStr::to_str) {
        let token = normalize_match_token(stem);
        if !token.is_empty() {
            out.push((
                token.into_boxed_str(),
                path.to_string_lossy().into_owned().into_boxed_str(),
            ));
        }
    }
}

fn collect_lnk_entries(dir: &Path, depth: u8, out: &mut Vec<(Box<str>, Box<str>)>) {
    if depth > MAX_START_MENU_DEPTH || out.len() >= MAX_START_MENU_LINKS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_START_MENU_LINKS {
            break;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            collect_lnk_entries(&path, depth + 1, out);
        } else if file_type.is_file() {
            push_lnk_if_matching(&path, out);
        }
    }
}

fn start_menu_links() -> &'static [(Box<str>, Box<str>)] {
    START_MENU_LINKS.get_or_init(|| {
        let mut out = Vec::new();
        for root in start_menu_roots() {
            collect_lnk_entries(&root, 0, &mut out);
        }
        out.into_boxed_slice()
    })
}

fn push_unique_token(tokens: &mut Vec<String>, raw: &str) {
    let token = normalize_match_token(raw);
    if !token.is_empty() && !tokens.contains(&token) {
        tokens.push(token);
    }
}

fn candidate_tokens(app_id: &str, norm_app: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    push_unique_token(&mut tokens, norm_app);
    let trimmed = app_id.trim().trim_matches('"');
    if trimmed.contains(['\\', '/']) {
        if let Some(stem) = Path::new(trimmed)
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
        {
            push_unique_token(&mut tokens, stem);
        }
    } else if !trimmed.is_empty() {
        let base = trimmed.split('!').next().unwrap_or(trimmed);
        let family = base.split('_').next().unwrap_or(base);
        push_unique_token(&mut tokens, family);
        if let Some(tail) = family.rsplit('.').next() {
            push_unique_token(&mut tokens, tail);
        }
    }
    tokens
}

fn find_start_menu_lnk(app_id: &str, norm_app: &str) -> Option<&'static str> {
    let candidates = candidate_tokens(app_id, norm_app);
    if candidates.is_empty() {
        return None;
    }
    let links = start_menu_links();
    for cand in &candidates {
        if let Some((_, path)) = links
            .iter()
            .find(|(stem, _)| stem.as_ref() == cand.as_str())
        {
            return Some(path.as_ref());
        }
    }
    let mut best: Option<(&str, usize)> = None;
    for cand in candidates.iter().filter(|c| c.len() >= 3) {
        for (stem, path) in links {
            if stem.contains(cand.as_str())
                && best.is_none_or(|(_, best_len)| stem.len() < best_len)
            {
                best = Some((path.as_ref(), stem.len()));
            }
        }
    }
    best.map(|(path, _)| path)
}

fn resolve_logo_uncached(app_id: &str, norm_app: &str) -> Option<RgbaImage> {
    winrt_aumid_logo(app_id)
        .or_else(|| crate::shell_icon_cache::extract_registered_app_icon_rgba(app_id, 64))
        .or_else(|| direct_file_logo(app_id))
        .or_else(|| {
            find_start_menu_lnk(app_id, norm_app)
                .and_then(|lnk| crate::shell_icon_cache::extract_app_icon_rgba(lnk, false))
        })
        .map(crate::shell_icon_cache::crop_icon_padding)
        .map(bound_logo_image)
}

pub(super) fn resolve_logo(app_id: &str, norm_app: &str) -> Option<RgbaImage> {
    let key = format!(
        "{}\0{}",
        app_id.trim().to_ascii_lowercase(),
        norm_app.trim().to_ascii_lowercase()
    );
    if key == "\0" {
        return None;
    }
    {
        let mut guard = LOGO_CACHE.lock();
        if let Some(cache) = guard.as_mut()
            && let LogoLookup::Hit(cached) = cache.get(&key)
        {
            return cached;
        }
    }
    let resolved = resolve_logo_uncached(app_id, norm_app);
    let mut guard = LOGO_CACHE.lock();
    let cache = guard.get_or_insert_with(LogoCache::default);
    cache.insert(key, resolved.clone());
    resolved
}

pub(super) fn trim_logo_cache() {
    let mut guard = LOGO_CACHE.lock();
    if let Some(cache) = guard.as_mut() {
        cache.trim_idle(IDLE_LOGO_CACHE_KEEP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_fallback_resolves_direct_exe_and_normalizes_start_menu_tokens() {
        let img = resolve_logo(r"C:\Windows\explorer.exe", "").unwrap();
        assert!(img.width() > 0 && img.height() > 0);
        assert!(
            img.pixels()
                .any(|p| p[3] > 32 && (p[0] != p[1] || p[1] != p[2]))
        );
        let tokens = candidate_tokens("Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "Photos");
        assert!(tokens.iter().any(|t| t == "photos"));
        assert!(tokens.iter().any(|t| t == "microsoftwindowsphotos"));
        assert!(resolve_logo("", "").is_none());
    }

    #[test]
    fn logo_cache_bounds_decoded_edge_and_enforces_lru_byte_budget() {
        let oversized = RgbaImage::from_pixel(512, 256, image::Rgba([20, 40, 80, 255]));
        let bounded = bound_logo_image(oversized);
        assert_eq!(bounded.dimensions(), (MAX_LOGO_EDGE, MAX_LOGO_EDGE / 2));

        let mut padded = RgbaImage::new(512, 512);
        for y in 192..320 {
            for x in 192..320 {
                padded.put_pixel(x, y, image::Rgba([20, 120, 240, 255]));
            }
        }
        let cropped_then_bounded =
            bound_logo_image(crate::shell_icon_cache::crop_icon_padding(padded));
        assert!(
            cropped_then_bounded.width() >= 128 && cropped_then_bounded.width() <= MAX_LOGO_EDGE
        );

        let small = RgbaImage::from_pixel(48, 48, image::Rgba([10, 20, 30, 255]));
        assert_eq!(bound_logo_image(small).dimensions(), (48, 48));

        let mut cache = LogoCache::default();
        for idx in 0..40 {
            cache.insert(
                format!("app-{idx}"),
                Some(RgbaImage::new(MAX_LOGO_EDGE, MAX_LOGO_EDGE)),
            );
        }
        assert!(cache.entries.len() <= MAX_CACHED_LOGOS);
        assert!(cache.total_bytes <= MAX_LOGO_CACHE_BYTES);
        assert!(matches!(cache.get("app-0"), LogoLookup::Miss));
        assert!(matches!(cache.get("app-39"), LogoLookup::Hit(Some(_))));

        cache.trim_idle(IDLE_LOGO_CACHE_KEEP);
        assert!(cache.entries.len() <= IDLE_LOGO_CACHE_KEEP);
    }
}
