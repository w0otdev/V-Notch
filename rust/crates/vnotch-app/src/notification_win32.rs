//! M05 delivers on its own event queue, separate from weather and media.
use super::{
    GetCapture, HWND, MSG, POINT, Preview, RELEASE, ReleaseCapture, SetCapture, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSELEAVE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};
use crate::Result;
use crate::media::report;
use crate::notification::Banner;
use image::RgbaImage;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use vnotch_core::ai_usage::{AiQuotaAlert, AiQuotaWindow};
use vnotch_core::platform::can_probe_local_filesystem_path;
use vnotch_core::settings::NotchSettings;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::{
    AppNotificationEventPayload as Message, M05Event, NotificationMonitorHost,
    read_aumid_logo_bytes, shared_runtime, toast_activation::activate_notification,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_SPACE};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_delivery_checks_consent_and_expiry_after_waiting() {
        let mut data = vnotch_core::settings::NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            track_claude_usage: true,
            enable_local_only_mode: false,
            allow_online_ai: true,
            ..Default::default()
        };
        let mut pending = Quotas::default();
        pending.preview(50, 0, 100);
        let codex = pending.preview.take().unwrap();
        pending.preview(20, 1, 100);
        let claude = pending.preview.take().unwrap();
        pending.enqueue(codex.clone());
        pending.enqueue(claude.clone());
        pending.enqueue(claude.clone());
        assert_eq!(pending.alerts.len(), 2);
        data.enable_local_only_mode = true;
        assert_eq!(pending.take(&data, 200), [claude.clone()]);
        pending.alerts = vec![codex, claude];
        assert!(pending.take(&data, 3700).is_empty());
        data.enable_ai_usage_monitoring = false;
        pending.preview(20, 1, 4000);
        assert_eq!(pending.take(&data, 4001)[0].window.used_percent, 81.0);
        assert!(pending.is_empty());
        pending.preview(99, 1, 4100);
        pending.preview(20, 2, 4100);
        assert!(pending.is_empty());
    }

    fn sample_alert(
        provider: &str,
        duration: i32,
        reset: Option<i64>,
        threshold_percent: i32,
    ) -> AiQuotaAlert {
        AiQuotaAlert {
            provider: provider.into(),
            window: AiQuotaWindow {
                label_key: "aiUsage.primary".into(),
                used_percent: f64::from(101 - threshold_percent),
                duration_minutes: Some(duration),
                resets_at_unix_sec: reset,
                bucket: None,
            },
            threshold_percent,
        }
    }

    #[test]
    fn quota_can_replace_a_device_glance_but_waits_for_a_system_banner() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            widget: true,
            island: false,
        })?;
        view.show_device(
            crate::device_notice::Connection {
                name: "Studio".into(),
                icon: 1,
                connected: true,
            },
            290.0,
            0.0,
        )?;
        assert!(quota_slot_available(&view));
        let frame = view.frame(200.0);
        view.notification = Some(Banner::new(&frame, (404.0, 78.0, 24.0), None, 200.0));
        assert!(!quota_slot_available(&view));
        view.notification.as_mut().unwrap().dismiss(240.0, 0);
        assert!(!quota_slot_available(&view));
        Ok(())
    }

    #[test]
    fn quota_filtering_checks_tracking_online_and_exact_expiry() {
        let mut data = NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            track_claude_usage: true,
            enable_local_only_mode: false,
            allow_online_ai: true,
            ..Default::default()
        };
        let mut pending = Quotas::default();
        pending.enqueue(sample_alert("Codex", 300, Some(100), 20));
        pending.enqueue(sample_alert("Claude", 300, Some(101), 20));
        pending.enqueue(sample_alert("Claude", 10080, None, 20));
        let taken = pending.take(&data, 100);
        assert_eq!(taken.len(), 2);
        assert!(taken.iter().all(|a| a.provider == "Claude"));

        data.allow_online_ai = false;
        pending.enqueue(sample_alert("Codex", 300, Some(500), 20));
        pending.enqueue(sample_alert("Claude", 300, Some(500), 20));
        assert_eq!(pending.take(&data, 100).len(), 1);

        data.allow_online_ai = true;
        data.track_codex_usage = false;
        pending.enqueue(sample_alert("Codex", 300, Some(500), 20));
        assert!(pending.take(&data, 100).is_empty());

        data.track_codex_usage = true;
        data.track_claude_usage = false;
        pending.enqueue(sample_alert("Claude", 300, Some(500), 20));
        assert!(pending.take(&data, 100).is_empty());
    }

    #[test]
    fn quota_batch_cap_dedups_window_upgrades_and_reserves_preview_slot() {
        let data = NotchSettings {
            enable_ai_usage_monitoring: true,
            track_codex_usage: true,
            track_claude_usage: true,
            enable_local_only_mode: false,
            allow_online_ai: true,
            ..Default::default()
        };
        let mut pending = Quotas::default();
        pending.enqueue(sample_alert("Claude", 300, Some(500), 50));
        pending.enqueue(sample_alert("Claude", 300, Some(500), 20));
        assert_eq!(pending.alerts.len(), 1);
        assert_eq!(pending.alerts[0].threshold_percent, 20);
        for index in 1..5 {
            pending.enqueue(sample_alert("Claude", 300 + index, Some(500), 20));
        }
        pending.preview(50, 0, 100);
        let first = pending.take(&data, 100);
        assert_eq!(first.len(), 4);
        assert_eq!(first[0].provider, "Codex");
        assert_eq!(pending.take(&data, 100).len(), 2);
        assert!(pending.is_empty());
    }

    #[test]
    fn draining_only_displays_the_latest_and_ignores_late_arrivals() -> Result<()> {
        let mut session = Session::default();
        session.monitor = Some(NotificationMonitorHost::new());
        let queue = Arc::clone(session.monitor.as_ref().unwrap().events());
        let send = |id, ms| {
            queue.push(M05Event::AppNotificationReceived(Message {
                notification_id: id,
                creation_unix_ms: ms,
                ..Default::default()
            }))
        };
        send(1, 100)?;
        send(2, 200)?;
        send(3, 150)?;
        assert_eq!(session.latest().unwrap().notification_id, 2);
        send(1, 100)?;
        assert!(session.latest().is_none());
        send(4, 200)?;
        assert_eq!(session.latest().unwrap().notification_id, 4);
        Ok(())
    }

    #[test]
    fn stale_click_result_cannot_dismiss_a_replacement() -> Result<()> {
        let mut session = Session::default();
        session.bind(&Message::default(), 123);
        let stale = session.active.as_ref().unwrap().results.clone();
        session.bind(&Message::default(), 0);
        assert_eq!(stale.target_hwnd(), 0);
        stale.push(Reply::Opened(true))?;
        assert!(session.replies().is_empty());
        session
            .active
            .as_ref()
            .unwrap()
            .results
            .push(Reply::Opened(false))?;
        assert!(matches!(&session.replies()[..], [Reply::Opened(false)]));
        Ok(())
    }

    #[test]
    fn drag_offset_is_scaled_once_and_does_not_move_the_saved_anchor() {
        let origin = POINT { x: -780, y: 60 };
        let moved = position(origin, (80.0, -2.0), 1.5);
        assert_eq!((moved.x, moved.y), (-660, 57));
        assert_eq!(position(origin, (0.0, 0.0), 1.5).x, -780);
    }

    #[test]
    fn captured_moves_outside_do_not_hold_the_timeout_after_cancel() {
        let mut banner = Banner::new(&Default::default(), (404.0, 78.0, 24.0), Some(1500), 0.0);
        banner.hover(true, 100.0);
        banner.press((100.0, 20.0), 200);
        banner_move(&mut banner, (130.0, 20.0), (1.2, 0.5), (300.0, 300));
        assert!(!banner.hovered());
        assert!(banner.dragging());
        assert_eq!(banner.deadline(), None);
        banner.cancel(400.0);
        assert_eq!(banner.deadline(), Some(1800.0));
    }

    #[test]
    fn banner_move_tracks_cursor_light_and_skips_unchanged_positions() {
        let shell = crate::motion::Frame {
            width: 230.0,
            height: 34.0,
            radius: 8.0,
            ..Default::default()
        };
        let mut banner = Banner::new(&shell, (404.8, 78.0, 24.0), None, 0.0);
        assert!(banner_move(
            &mut banner,
            (10.0, 10.0),
            (0.2, 0.5),
            (800.0, 800)
        ));
        assert!(!banner_move(
            &mut banner,
            (10.0, 10.0),
            (0.2, 0.5),
            (810.0, 810)
        ));
        assert!(banner_move(
            &mut banner,
            (20.0, 10.0),
            (0.8, 0.5),
            (820.0, 820)
        ));
        let mut frame = shell;
        banner.apply(&mut frame, 820.0);
        let offset = frame.notification.unwrap().light_offset;
        assert!((offset.0 - 0.3).abs() < 1e-12 && offset.1.abs() < 1e-12);
    }

    #[test]
    fn logo_fallback_resolves_direct_exe_and_normalizes_start_menu_tokens() {
        let img = logo(r"C:\Windows\explorer.exe").unwrap();
        assert!(img.width() > 0 && img.height() > 0);
        assert!(
            img.pixels()
                .any(|p| p[3] > 32 && (p[0] != p[1] || p[1] != p[2]))
        );
        let tokens = candidate_tokens("Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "Photos");
        assert!(tokens.iter().any(|t| t == "photos"));
        assert!(tokens.iter().any(|t| t == "microsoftwindowsphotos"));
        assert!(logo("").is_none());
    }

    #[test]
    fn logo_cache_bounds_decoded_edge_and_enforces_lru_byte_budget() {
        let oversized = RgbaImage::from_pixel(512, 256, image::Rgba([20, 40, 80, 255]));
        let bounded = bound_logo_image(oversized);
        assert_eq!(bounded.dimensions(), (MAX_LOGO_EDGE, MAX_LOGO_EDGE / 2));

        // Padded logos must be cropped before bounding so visible detail stays full resolution.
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

    #[test]
    fn disabling_notifications_clears_active_device_and_charging_notices() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            widget: false,
            island: false,
        })?;
        let mut renderer = crate::render::Renderer::new(96, false)?;
        let device = crate::device_notice::Connection {
            name: "Studio Headphones".into(),
            icon: 1,
            connected: true,
        };
        assert!(renderer.show_device(&mut view, device, 0.0)?);
        assert!(view.device.is_some() && renderer.device_panel.is_some());
        clear_device_notice_state(&mut view, &mut renderer);
        assert!(view.device.is_none() && renderer.device_panel.is_none());

        let charge = crate::battery::Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            is_plugged_in: true,
            percentage: 82,
            ..Default::default()
        });
        assert!(renderer.show_charge(&mut view, charge, 100.0)?);
        assert!(view.device.is_some() && renderer.charge_panel.is_some());
        clear_device_notice_state(&mut view, &mut renderer);
        assert!(view.device.is_none() && renderer.charge_panel.is_none());
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Quotas {
    preview: Option<AiQuotaAlert>,
    alerts: Vec<AiQuotaAlert>,
}

impl Quotas {
    fn enqueue(&mut self, alert: AiQuotaAlert) {
        if let Some(previous) = self.alerts.iter_mut().find(|old| {
            old.provider == alert.provider
                && old.window.duration_minutes == alert.window.duration_minutes
                && old.window.label_key == alert.window.label_key
                && old.window.bucket == alert.window.bucket
        }) {
            *previous = alert;
            return;
        }
        // Match the bounded tracker in vnotch_core::ai_usage.
        if self.alerts.len() == 256 {
            self.alerts.remove(0);
        }
        self.alerts.push(alert);
    }

    pub(super) fn preview(&mut self, threshold: usize, provider: isize, now: i64) {
        let (20 | 50, 0 | 1) = (threshold, provider) else {
            return;
        };
        let threshold_percent = if threshold == 20 { 20 } else { 50 };
        self.preview = Some(AiQuotaAlert {
            provider: if provider == 1 { "Claude" } else { "Codex" }.into(),
            window: AiQuotaWindow {
                label_key: "aiUsage.primary".into(),
                used_percent: f64::from(101 - threshold_percent),
                duration_minutes: Some(300),
                resets_at_unix_sec: Some(now.saturating_add(3600)),
                bucket: None,
            },
            threshold_percent,
        });
    }

    fn is_empty(&self) -> bool {
        self.alerts.is_empty() && self.preview.is_none()
    }

    fn take(&mut self, data: &NotchSettings, now: i64) -> Vec<AiQuotaAlert> {
        let mut visible = Vec::new();
        visible.extend(self.preview.take());
        self.alerts.retain(|alert| {
            data.enable_ai_usage_monitoring
                && alert
                    .window
                    .resets_at_unix_sec
                    .is_none_or(|reset| reset > now)
                && match alert.provider.as_str() {
                    "Codex" => {
                        data.track_codex_usage
                            && !data.enable_local_only_mode
                            && data.allow_online_ai
                    }
                    "Claude" => data.track_claude_usage,
                    _ => false,
                }
        });
        // Four rows plus both headers fit inside the 416 DIP render target.
        let count = (4 - visible.len()).min(self.alerts.len());
        visible.extend(self.alerts.drain(..count));
        visible
    }
}

enum Reply {
    Logo(RgbaImage),
    Opened(bool),
}

// Each banner owns its completion queue. A late logo or click result can never
// be consumed by the next banner, even for a recycled OS notification ID.
struct Active {
    id: u32,
    created: i64,
    app: String,
    results: Arc<EventQueue<Reply>>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.results.set_target_hwnd(0);
    }
}

#[derive(Default)]
pub(super) struct Session {
    monitor: Option<NotificationMonitorHost>,
    last_ms: i64,
    active: Option<Active>,
    focused: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(host) = &self.monitor {
            host.events().set_target_hwnd(0);
        }
    }
}

fn send(queue: &EventQueue<Reply>, value: Reply) {
    if let Err(error) = queue.push(value) {
        report(format_args!("Notification result: {error}"));
    }
}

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

fn resolve_logo(app_id: &str, norm_app: &str) -> Option<RgbaImage> {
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

fn logo(app: &str) -> Option<RgbaImage> {
    resolve_logo(app, "")
}

impl Session {
    fn latest(&mut self) -> Option<Message> {
        let mut pending = Vec::new();
        self.monitor
            .as_ref()?
            .events()
            .drain_into(&mut pending, usize::MAX);
        let message = pending
            .into_iter()
            .filter_map(|event| match event {
                M05Event::AppNotificationReceived(item)
                    if item.creation_unix_ms >= self.last_ms =>
                {
                    Some(item)
                }
                _ => None,
            })
            .max_by_key(|item| item.creation_unix_ms)?;
        self.last_ms = message.creation_unix_ms;
        Some(message)
    }

    fn bind(&mut self, message: &Message, hwnd: isize) {
        let results = Arc::new(EventQueue::new(2, hwnd, WM_VNOTCH_WAKE));
        self.active = Some(Active {
            id: message.notification_id,
            created: message.creation_unix_ms,
            app: message.app_id.clone(),
            results: Arc::clone(&results),
        });
        if (!message.app_id.is_empty() || !message.normalized_app.is_empty())
            && let Ok(runtime) = shared_runtime()
        {
            let app_id = message.app_id.clone();
            let norm_app = message.normalized_app.clone();
            runtime.spawn_blocking(move || {
                if results.target_hwnd() != 0 {
                    let image = if norm_app.is_empty() {
                        logo(&app_id)
                    } else {
                        resolve_logo(&app_id, &norm_app)
                    };
                    if let Some(image) = image {
                        send(&results, Reply::Logo(image));
                    }
                }
            });
        }
    }

    fn replies(&self) -> Vec<Reply> {
        let mut items = Vec::new();
        if let Some(active) = &self.active {
            active.results.drain_into(&mut items, 2);
        }
        items
    }

    fn activate(&self, banner: &mut Banner, now: f64, keyboard: bool) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let Ok(runtime) = shared_runtime() else {
            report(format_args!("Notification activation worker unavailable"));
            return false;
        };
        if !banner.begin_activation(now, keyboard) {
            return false;
        }
        let (id, created, app) = (active.id, active.created, active.app.clone());
        let queue = Arc::clone(&active.results);
        runtime.spawn_blocking(move || {
            let opened = activate_notification(id, created, &app);
            send(&queue, Reply::Opened(opened));
        });
        true
    }
}

pub(super) fn position(anchor: POINT, offset: (f64, f64), scale: f64) -> POINT {
    use vnotch_core::platform::round_to_i32_ties_even;
    POINT {
        x: anchor
            .x
            .saturating_add(round_to_i32_ties_even(offset.0 * scale)),
        y: anchor
            .y
            .saturating_add(round_to_i32_ties_even(offset.1 * scale)),
    }
}

// Client coordinates would feed the moving popup's offset back into each sample.
fn screen_point(msg: &MSG, scale: f64) -> (f64, f64) {
    (f64::from(msg.pt.x) / scale, f64::from(msg.pt.y) / scale)
}

fn banner_move(
    banner: &mut Banner,
    point: (f64, f64),
    norm: (f64, f64),
    (now, ms): (f64, i64),
) -> bool {
    let was_hovered = banner.hovered();
    let dragging = banner.pressed();
    let inside = (0.0..=1.0).contains(&norm.0) && (0.0..=1.0).contains(&norm.1);
    banner.hover(inside, now);
    let light = banner.set_light(norm);
    banner.drag(point, ms);
    was_hovered != inside || dragging || light
}

fn quota_slot_available(view: &crate::motion::MainView) -> bool {
    view.target() == vnotch_core::platform::NotchView::Compact
        && !view.running()
        && !view.completing()
        && view.notification.is_none()
}

fn press_banner(
    hwnd: HWND,
    banner: &mut Banner,
    (point, norm): ((f64, f64), (f64, f64)),
    (now, ms): (f64, i64),
) {
    banner.hover(true, now);
    banner.set_light(norm);
    banner.press(point, ms);
    // SAFETY: Capture belongs to the thread that owns our popup.
    unsafe {
        SetCapture(hwnd);
        if GetCapture() != hwnd {
            banner.cancel(now);
        }
    }
}

fn release_capture(hwnd: HWND) {
    // SAFETY: Only release our own capture. WM_CAPTURECHANGED is forwarded
    // asynchronously and may arrive after another pointer-down.
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
}

fn clear_device_notice_state(
    view: &mut crate::motion::MainView,
    renderer: &mut crate::render::Renderer,
) {
    view.device = None;
    renderer.device_panel = None;
    renderer.charge_panel = None;
}

impl Preview {
    fn prepare_banner_input(&mut self, now: f64) {
        self.hover_due = None;
        self.panels.keyboard_focus = None;
        self.panels.tooltip.hide();
        let inside = std::mem::take(&mut self.view.hovered) && !super::outside_shell();
        if inside && let Some(banner) = &mut self.view.notification {
            // A stationary pointer over the compact view already owns leave tracking.
            banner.hover(true, now);
        }
        let cursor = if self.surface.renderer.quota.is_some() {
            super::CursorKind::Arrow
        } else {
            super::CursorKind::Hand
        };
        super::CURSOR_KIND.set(cursor);
    }

    pub(super) fn receive_usage(&mut self) -> bool {
        let Some(host) = &self.view.usage else {
            return false;
        };
        let mut events = Vec::new();
        host.events().drain_into(&mut events, usize::MAX);
        let mut changed = false;
        for event in events {
            if let M05Event::AiUsageUpdated(snapshot) = event {
                if self.view.settings.enable_ai_usage_monitoring {
                    for alert in snapshot.alerts {
                        self.quotas.enqueue(alert);
                    }
                }
                changed = true;
            }
        }
        changed && (self.usage_visible() || !self.quotas.is_empty())
    }

    pub(super) fn present_quotas(&mut self, now: f64) -> Result<bool> {
        if self.quotas.is_empty()
            || self.visibility.hidden()
            || self.panels.spotlight_owns_notch
            || !quota_slot_available(&self.view)
        {
            return Ok(false);
        }
        let alerts = self
            .quotas
            .take(&self.view.settings, crate::usage_view::now_seconds()?);
        if !alerts.is_empty() {
            let reduced = super::reduce_motion(&self.view);
            let fps = super::frame_clock::dialog_fps(&self.view.settings, Some(self.clock.refresh));
            self.surface
                .renderer
                .notify_quota(&mut self.view, &alerts, (now, fps, reduced))?;
            self.release_banner_focus();
            self.notifications.active = None;
            self.prepare_banner_input(now);
            return Ok(true);
        }
        Ok(false)
    }

    fn release_banner_focus(&mut self) {
        if std::mem::take(&mut self.notifications.focused)
            && !self.editing()
            && let Err(error) = self.focus_editor(false)
        {
            report(format_args!("Release notification focus: {error}"));
        }
    }

    pub(super) fn clear_banner(&mut self) {
        self.release_banner_focus();
        if self.notifications.active.take().is_some() || self.surface.renderer.quota.is_some() {
            release_capture(self.hwnd);
            super::CURSOR_KIND.set(super::CursorKind::Arrow);
        }
        self.view.notification = None;
        self.surface.renderer.notice = None;
        self.surface.renderer.quota = None;
    }

    pub(super) fn configure_notifications(&mut self, enabled: bool) {
        if !enabled || self.probe {
            if self.surface.renderer.quota.is_none() {
                self.clear_banner();
            }
            if !enabled {
                clear_device_notice_state(&mut self.view, &mut self.surface.renderer);
            }
            self.notifications = Session::default();
        } else if self.notifications.monitor.is_none() {
            let monitor = NotificationMonitorHost::new();
            monitor.events().set_target_hwnd(self.hwnd as isize);
            monitor.set_enabled(true);
            self.notifications.monitor = Some(monitor);
        }
    }

    fn apply_notification_replies(&mut self, now: f64) -> bool {
        let Some(banner) = &mut self.view.notification else {
            return false;
        };
        let replies = self.notifications.replies();
        let changed = !replies.is_empty();
        for reply in replies {
            match reply {
                Reply::Logo(image) => {
                    if let Some(panel) = &mut self.surface.renderer.notice {
                        panel.set_logo(image);
                    }
                }
                Reply::Opened(success) => {
                    if !success {
                        report(format_args!("Could not open notification source"));
                    }
                    banner.finish_activation(success, now);
                }
            }
        }
        changed
    }

    fn notification_area(&self) -> (f64, f64) {
        self.display_bounds
            .as_ref()
            .map_or((f64::INFINITY, f64::INFINITY), |screen| {
                screen.notification_area(
                    self.monitor_center.y,
                    self.surface.scale,
                    self.view.island,
                )
            })
    }

    pub(super) fn present_notification(
        &mut self,
        item: &Message,
        now: f64,
        ms: i64,
    ) -> Result<bool> {
        let area = self.notification_area();
        match self
            .surface
            .renderer
            .notify_in_area(&mut self.view, item, (now, area))
        {
            Ok(true) => {
                release_capture(self.hwnd);
                self.notifications.bind(item, self.hwnd as isize);
                self.prepare_banner_input(now);
                self.check_visibility(ms)?;
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(error) => {
                report(format_args!("Notification layout: {error}"));
                Ok(false)
            }
        }
    }

    pub(super) fn refresh_notifications(&mut self, now: f64, ms: i64) -> Result<bool> {
        if self
            .startup
            .as_ref()
            .is_some_and(|startup| startup.blocked(now))
            || self.panels.spotlight_owns_notch
        {
            let _ = self.notifications.latest();
            return Ok(self.apply_notification_replies(now));
        }
        if let Some(item) = self.notifications.latest() {
            if self.visibility.hidden() {
                self.wake_from_idle(ms);
                if self.visibility.hidden() {
                    return Ok(self.apply_notification_replies(now));
                }
            }
            if self.present_notification(&item, now, ms)? {
                return Ok(true);
            }
        }
        Ok(self.apply_notification_replies(now))
    }

    fn release_banner(&mut self, x: f64, now: f64, ms: i64) {
        let Some(banner) = &mut self.view.notification else {
            return;
        };
        let was_closing = banner.closing();
        let click = banner.release(x, ms);
        release_capture(self.hwnd);
        if click && self.surface.renderer.quota.is_some() {
            banner.dismiss(now, 0);
            self.play_cue(vnotch_core::audio::InteractionCue::Click);
        } else if (click && self.notifications.activate(banner, now, false))
            || (!was_closing && banner.closing())
        {
            self.play_cue(vnotch_core::audio::InteractionCue::Click);
        }
    }

    fn banner_light_norm(&mut self, msg: &MSG, now: f64) -> (f64, f64) {
        let frame = self.view.frame(now);
        let (local_x, local_y) = self.notch_point(msg.lParam, frame.width);
        (
            local_x / frame.width.max(1.0),
            local_y / frame.height.max(1.0),
        )
    }

    fn banner_key(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        if msg.message != WM_KEYDOWN {
            return None;
        }
        let banner = self.view.notification.as_mut()?;
        if banner.closing() {
            return Some(false);
        }
        match u16::try_from(msg.wParam).ok()? {
            VK_ESCAPE => {
                banner.dismiss_immediate(now);
                release_capture(self.hwnd);
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
                Some(true)
            }
            VK_RETURN | VK_SPACE => {
                if msg.lParam & (1 << 30) != 0 {
                    return Some(false);
                }
                if self.surface.renderer.quota.is_some() {
                    banner.dismiss_immediate(now);
                    release_capture(self.hwnd);
                } else if !self.notifications.activate(banner, now, true) {
                    return Some(false);
                }
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
                Some(true)
            }
            _ => None,
        }
    }

    fn banner_move_msg(
        &mut self,
        msg: &MSG,
        norm: (f64, f64),
        (now, ms): (f64, i64),
    ) -> Option<bool> {
        let banner = self.view.notification.as_mut()?;
        let point = screen_point(msg, self.surface.scale);
        if banner.pressed() && msg.wParam & 1 == 0 {
            banner.cancel(now);
            release_capture(self.hwnd);
            banner_move(banner, point, norm, (now, ms));
            return Some(true);
        }
        Some(banner_move(banner, point, norm, (now, ms)))
    }

    fn dismiss_banner_rclick(&mut self, now: f64) {
        if let Some(banner) = &mut self.view.notification {
            banner.dismiss(now, 0);
        }
        release_capture(self.hwnd);
        self.play_cue(vnotch_core::audio::InteractionCue::Click);
    }

    fn banner_pointer(
        &mut self,
        msg: &MSG,
        norm: (f64, f64),
        (now, ms): (f64, i64),
    ) -> Option<bool> {
        if msg.message == WM_MOUSEMOVE {
            return self.banner_move_msg(msg, norm, (now, ms));
        }
        let banner = self.view.notification.as_mut()?;
        let point = screen_point(msg, self.surface.scale);
        match msg.message {
            WM_MOUSELEAVE => banner.hover(false, now),
            WM_LBUTTONDOWN if !banner.closing() => {
                press_banner(self.hwnd, banner, (point, norm), (now, ms));
            }
            WM_LBUTTONUP if banner.pressed() => {
                banner.hover(!super::outside_shell(), now);
                self.release_banner(point.0, now, ms);
            }
            // SAFETY: Ignore capture changes queued before a fresh pointer press.
            RELEASE if unsafe { GetCapture() } != self.hwnd && banner.pressed() => {
                banner.hover(!super::outside_shell(), now);
                banner.cancel(now);
            }
            WM_RBUTTONUP if !banner.closing() => self.dismiss_banner_rclick(now),
            WM_MOUSEWHEEL
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | super::WM_RBUTTONDOWN
            | WM_RBUTTONUP => return Some(false),
            _ => return None,
        }
        Some(true)
    }

    pub(super) fn banner_input(&mut self, msg: &MSG, now: f64, ms: i64) -> Result<Option<bool>> {
        if self.view.notification.is_none() {
            return Ok(None);
        }
        if msg.message == super::BLUR {
            self.release_banner_focus();
            return Ok(None);
        }
        if let Some(redraw) = self.banner_key(msg, now) {
            return Ok(Some(redraw));
        }
        let norm = if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN) {
            self.track_leave()?;
            let norm = self.banner_light_norm(msg, now);
            // Sampling can complete a reduced-motion dismissal during this message.
            if self.view.notification.is_none() {
                return Ok(Some(true));
            }
            norm
        } else {
            (0.5, 0.5)
        };
        if msg.message == WM_LBUTTONDOWN
            && self.surface.renderer.quota.is_none()
            && self
                .view
                .notification
                .as_ref()
                .is_some_and(|banner| !banner.closing())
        {
            self.focus_editor(true)?;
            self.notifications.focused = true;
        }
        Ok(self.banner_pointer(msg, norm, (now, ms)))
    }
}
