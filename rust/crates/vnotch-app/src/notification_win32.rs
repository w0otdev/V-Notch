use super::{
    GetCapture, HWND, MSG, POINT, Preview, RELEASE, ReleaseCapture, SetCapture, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSELEAVE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};
use crate::Result;
use crate::media::report;
use crate::notification::Banner;
use image::RgbaImage;
use std::sync::Arc;
use vnotch_core::ai_usage::{AiQuotaAlert, AiQuotaWindow};
use vnotch_core::settings::NotchSettings;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::{
    AppNotificationEventPayload as Message, M05Event, NotificationMonitorHost, shared_runtime,
    toast_activation::activate_notification,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_SPACE};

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
    fn reminder_activation_distinguishes_key_repeat_and_pointer_release() {
        let mut banner = Banner::new(
            &crate::motion::Frame::default(),
            (404.8, 78.0, 24.0),
            None,
            0.0,
        );
        let mut session = Session::default();
        session.reminder = Some(0);
        let mut input = BannerInput {
            hwnd: std::ptr::null_mut(),
            banner: &mut banner,
            notifications: &session,
            quota: false,
            scale: 1.0,
        };
        for key in [VK_RETURN, VK_SPACE] {
            let mut msg = MSG {
                message: WM_KEYDOWN,
                wParam: usize::from(key),
                ..Default::default()
            };
            assert!(matches!(
                input.banner_key(&msg, 800.0),
                Some(BannerEffect::OpenReminder { keyboard: true })
            ));
            msg.lParam = 1 << 30;
            assert!(matches!(
                input.banner_key(&msg, 810.0),
                Some(BannerEffect::Redraw(false))
            ));
        }
        input.banner.press((10.0, 10.0), 820);
        assert!(matches!(
            input.release_banner(10.0, 850.0, 850),
            BannerEffect::OpenReminder { keyboard: false }
        ));
        assert!(!input.banner.pressed());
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
        assert!(view.device.is_some() && renderer.notices.device().is_some());
        clear_device_notice_state(&mut view, &mut renderer);
        assert!(view.device.is_none() && renderer.notices.device().is_none());

        let charge = crate::battery::Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            is_plugged_in: true,
            percentage: 82,
            ..Default::default()
        });
        assert!(renderer.show_charge(&mut view, charge, 100.0)?);
        assert!(view.device.is_some() && renderer.notices.charge().is_some());
        clear_device_notice_state(&mut view, &mut renderer);
        assert!(view.device.is_none() && renderer.notices.charge().is_none());
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Quotas {
    preview: Option<AiQuotaAlert>,
    alerts: Vec<AiQuotaAlert>,
}

impl Quotas {
    pub(super) fn receive_usage(&mut self, view: &crate::motion::MainView) -> bool {
        let Some(host) = &view.usage else {
            return false;
        };
        let mut events = Vec::new();
        host.events().drain_into(&mut events, usize::MAX);
        let mut changed = false;
        for event in events {
            if let M05Event::AiUsageUpdated(snapshot) = event {
                if view.settings.enable_ai_usage_monitoring {
                    for alert in snapshot.alerts {
                        self.enqueue(alert);
                    }
                }
                changed = true;
            }
        }
        changed && (super::UsageRefresh::visible(view) || !self.is_empty())
    }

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
        let count = (4 - visible.len()).min(self.alerts.len());
        visible.extend(self.alerts.drain(..count));
        visible
    }
}

enum Reply {
    Logo(RgbaImage),
    Opened(bool),
}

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
    reminder: Option<usize>,
    pub(super) deferred: Option<Message>,
    pub(super) locked: bool,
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

impl Session {
    fn start(&mut self, hwnd: HWND) {
        if self.monitor.is_none() {
            let monitor = NotificationMonitorHost::new();
            monitor.events().set_target_hwnd(hwnd as isize);
            monitor.set_enabled(true);
            self.monitor = Some(monitor);
        }
    }

    fn apply_replies(
        &self,
        banner: &mut Option<Banner>,
        mut notice: Option<&mut crate::notification_view::Panel>,
        now: f64,
    ) -> bool {
        let Some(banner) = banner else {
            return false;
        };
        let replies = self.replies();
        let changed = !replies.is_empty();
        for reply in replies {
            match reply {
                Reply::Logo(image) => {
                    if let Some(panel) = notice.as_deref_mut() {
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
        self.reminder = None;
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
                if results.target_hwnd() != 0
                    && let Some(image) = super::notification_logo::resolve_logo(&app_id, &norm_app)
                {
                    send(&results, Reply::Logo(image));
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
    renderer.notices.clear_device();
}

#[derive(Clone, Copy)]
enum BannerEffect {
    Redraw(bool),
    Click,
    OpenReminder { keyboard: bool },
}

struct BannerInput<'a> {
    hwnd: HWND,
    banner: &'a mut Banner,
    notifications: &'a Session,
    quota: bool,
    scale: f64,
}

impl BannerInput<'_> {
    fn release_banner(&mut self, x: f64, now: f64, ms: i64) -> BannerEffect {
        let banner = &mut *self.banner;
        let was_closing = banner.closing();
        let click = banner.release(x, ms);
        release_capture(self.hwnd);
        if click && self.notifications.reminder.is_some() {
            BannerEffect::OpenReminder { keyboard: false }
        } else if click && self.quota {
            banner.dismiss(now, 0);
            BannerEffect::Click
        } else if (click && self.notifications.activate(banner, now, false))
            || (!was_closing && banner.closing())
        {
            BannerEffect::Click
        } else {
            BannerEffect::Redraw(true)
        }
    }

    fn banner_key(&mut self, msg: &MSG, now: f64) -> Option<BannerEffect> {
        let banner = &mut *self.banner;
        if banner.closing() {
            return Some(BannerEffect::Redraw(false));
        }
        match u16::try_from(msg.wParam).ok()? {
            VK_ESCAPE => {
                banner.dismiss_immediate(now);
                release_capture(self.hwnd);
                Some(BannerEffect::Click)
            }
            VK_RETURN | VK_SPACE => {
                if msg.lParam & (1 << 30) != 0 {
                    return Some(BannerEffect::Redraw(false));
                }
                if self.notifications.reminder.is_some() {
                    return Some(BannerEffect::OpenReminder { keyboard: true });
                } else if self.quota {
                    banner.dismiss_immediate(now);
                    release_capture(self.hwnd);
                } else if !self.notifications.activate(banner, now, true) {
                    return Some(BannerEffect::Redraw(false));
                }
                Some(BannerEffect::Click)
            }
            _ => None,
        }
    }

    fn banner_move_msg(&mut self, msg: &MSG, norm: (f64, f64), (now, ms): (f64, i64)) -> bool {
        let banner = &mut *self.banner;
        let point = screen_point(msg, self.scale);
        if banner.pressed() && msg.wParam & 1 == 0 {
            banner.cancel(now);
            release_capture(self.hwnd);
            banner_move(banner, point, norm, (now, ms));
            return true;
        }
        banner_move(banner, point, norm, (now, ms))
    }

    fn banner_pointer(
        &mut self,
        msg: &MSG,
        norm: (f64, f64),
        (now, ms): (f64, i64),
    ) -> Option<BannerEffect> {
        if msg.message == WM_MOUSEMOVE {
            return Some(BannerEffect::Redraw(self.banner_move_msg(
                msg,
                norm,
                (now, ms),
            )));
        }
        let banner = &mut *self.banner;
        let point = screen_point(msg, self.scale);
        match msg.message {
            WM_MOUSELEAVE => banner.hover(false, now),
            WM_LBUTTONDOWN if !banner.closing() => {
                press_banner(self.hwnd, banner, (point, norm), (now, ms));
            }
            WM_LBUTTONUP if banner.pressed() => {
                banner.hover(!super::outside_shell(), now);
                return Some(self.release_banner(point.0, now, ms));
            }
            // SAFETY: Ignore capture changes queued before a fresh pointer press.
            RELEASE if unsafe { GetCapture() } != self.hwnd && banner.pressed() => {
                banner.hover(!super::outside_shell(), now);
                banner.cancel(now);
            }
            WM_RBUTTONUP if !banner.closing() => {
                banner.dismiss(now, 0);
                release_capture(self.hwnd);
                return Some(BannerEffect::Click);
            }
            WM_MOUSEWHEEL
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | super::WM_RBUTTONDOWN
            | WM_RBUTTONUP => return Some(BannerEffect::Redraw(false)),
            _ => return None,
        }
        Some(BannerEffect::Redraw(true))
    }
}

impl Preview {
    pub(super) fn can_show_note_reminder(&self) -> bool {
        self.view.settings.show_system_notifications
            && self.view.navigation.contains(super::NotchView::Notes)
            && !self.notifications.locked
            && self.visibility.allows_note_reminder()
            && !self.panels.notch.in_spotlight()
            && !self.startup.active()
            && quota_slot_available(&self.view)
    }

    pub(super) fn note_reminder_due(&self) -> bool {
        self.can_show_note_reminder()
            && self
                .view
                .notes
                .next_reminder()
                .is_some_and(|time| time <= crate::notes::unix_now())
    }

    pub(super) fn present_note_reminder(&mut self, now: f64) -> Result<bool> {
        if !self.note_reminder_due() {
            return Ok(false);
        }
        if self.visibility.hidden() {
            self.wake_from_idle(super::desktop_layer::millis_i64(now));
        }
        let message = Message {
            normalized_app: self.surface.renderer.locale.get("nav.notes"),
            normalized_title: self.surface.renderer.locale.get("notes.due"),
            ..Message::default()
        };
        let area = self
            .placement
            .notification_area(self.surface.scale, self.view.island);
        if !self
            .surface
            .renderer
            .notify_in_area(&mut self.view, &message, (now, area))?
        {
            return Ok(false);
        }
        self.banner_session().release_banner_focus();
        self.notifications.active = None;
        self.notifications.reminder = self.view.notes.consume_due(crate::notes::unix_now(), now);
        self.banner_session().prepare_banner_input(now);
        Ok(true)
    }

    pub(super) fn present_quotas(&mut self, now: f64) -> Result<bool> {
        if self.quotas.is_empty()
            || self.visibility.hidden()
            || self.panels.notch.in_spotlight()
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
            self.banner_session().release_banner_focus();
            self.notifications.active = None;
            self.notifications.reminder = None;
            self.banner_session().prepare_banner_input(now);
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn present_deferred_notification(&mut self, now: f64) -> Result<bool> {
        if self.notifications.deferred.is_none()
            || !quota_slot_available(&self.view)
            || self.visibility.hidden()
            || self.panels.notch.in_spotlight()
            || self.notifications.locked
        {
            return Ok(false);
        }
        let Some(item) = self.notifications.deferred.take() else {
            return Ok(false);
        };
        self.present_notification(&item, now, super::desktop_layer::millis_i64(now))
    }

    pub(super) fn present_notification(
        &mut self,
        item: &Message,
        now: f64,
        ms: i64,
    ) -> Result<bool> {
        if self.notifications.reminder.is_some() && self.view.notification.is_some() {
            self.notifications.deferred = Some(item.clone());
            return Ok(false);
        }
        let area = self
            .placement
            .notification_area(self.surface.scale, self.view.island);
        match self
            .surface
            .renderer
            .notify_in_area(&mut self.view, item, (now, area))
        {
            Ok(true) => {
                release_capture(self.hwnd);
                self.notifications.deferred = None;
                self.notifications.bind(item, self.hwnd as isize);
                self.banner_session().prepare_banner_input(now);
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
        if self.startup.blocked(now) || self.panels.notch.in_spotlight() {
            let _ = self.notifications.latest();
            return Ok(self.notifications.apply_replies(
                &mut self.view.notification,
                self.surface.renderer.notices.notice_mut(),
                now,
            ));
        }
        if let Some(item) = self.notifications.latest() {
            if self.visibility.hidden() {
                self.wake_from_idle(ms);
                if self.visibility.hidden() {
                    return Ok(self.notifications.apply_replies(
                        &mut self.view.notification,
                        self.surface.renderer.notices.notice_mut(),
                        now,
                    ));
                }
            }
            if self.present_notification(&item, now, ms)? {
                return Ok(true);
            }
        }
        Ok(self.notifications.apply_replies(
            &mut self.view.notification,
            self.surface.renderer.notices.notice_mut(),
            now,
        ))
    }

    pub(super) fn banner_session(&mut self) -> BannerSession<'_> {
        BannerSession {
            hwnd: self.hwnd,
            notifications: &mut self.notifications,
            view: &mut self.view,
            surface: &mut self.surface,
            clipboard: &self.clipboard,
            page_input: &mut self.page_input,
            hover: &mut self.hover,
            tooltip: &mut self.panels.tooltip,
            probe: self.probe,
        }
    }
}

pub(super) struct BannerSession<'a> {
    hwnd: HWND,
    notifications: &'a mut Session,
    view: &'a mut super::MainView,
    surface: &'a mut super::Surface,
    clipboard: &'a super::tray_win32::Session,
    page_input: &'a mut super::PageInput,
    hover: &'a mut super::HoverTimer,
    tooltip: &'a mut super::Tooltip,
    probe: bool,
}

impl BannerSession<'_> {
    fn prepare_banner_input(&mut self, now: f64) {
        self.hover.cancel();
        self.page_input.keyboard_focus = None;
        self.tooltip.hide();
        let inside = std::mem::take(&mut self.view.hovered) && !super::outside_shell();
        if inside && let Some(banner) = &mut self.view.notification {
            banner.hover(true, now);
        }
        let cursor = if self.surface.renderer.notices.has_quota() {
            super::CursorKind::Arrow
        } else {
            super::CursorKind::Hand
        };
        super::WINDOW_INPUT.with(|input| input.cursor.set(cursor));
    }

    fn open_note_reminder(&mut self, now: f64) {
        if let Some(index) = self.notifications.reminder {
            self.clear_banner();
            self.view.navigate_tab(super::NotchView::Notes, now);
            self.view.notes.open_reminder(index, now);
        }
    }

    fn release_banner_focus(&mut self) {
        if std::mem::take(&mut self.notifications.focused)
            && !self.clipboard.editing(self.view, self.page_input)
            && let Err(error) = super::WindowInput::focus_editor(self.hwnd, false)
        {
            report(format_args!("Release notification focus: {error}"));
        }
    }

    pub(super) fn clear_banner(&mut self) {
        self.release_banner_focus();
        let reminder = self.notifications.reminder.take().is_some();
        if self.notifications.active.take().is_some()
            || self.surface.renderer.notices.has_quota()
            || reminder
        {
            release_capture(self.hwnd);
            super::WINDOW_INPUT.with(|input| input.cursor.set(super::CursorKind::Arrow));
        }
        self.view.notification = None;
        self.surface.renderer.notices.clear_banner();
    }

    pub(super) fn configure_notifications(&mut self, enabled: bool) {
        if !enabled || self.probe {
            if !self.surface.renderer.notices.has_quota() {
                self.clear_banner();
            }
            if !enabled {
                clear_device_notice_state(self.view, &mut self.surface.renderer);
            }
            *self.notifications = Session::default();
        } else {
            self.notifications.start(self.hwnd);
        }
    }

    fn banner_light_norm(&mut self, msg: &MSG, now: f64) -> (f64, f64) {
        let frame = self.view.frame(now);
        let (local_x, local_y) =
            self.surface
                .notch_point(msg.lParam, frame.width, self.view.island);
        (
            local_x / frame.width.max(1.0),
            local_y / frame.height.max(1.0),
        )
    }

    fn banner_controls(&mut self) -> Option<BannerInput<'_>> {
        Some(BannerInput {
            hwnd: self.hwnd,
            banner: self.view.notification.as_mut()?,
            notifications: self.notifications,
            quota: self.surface.renderer.notices.has_quota(),
            scale: self.surface.scale,
        })
    }

    fn apply_banner_effect(&mut self, effect: BannerEffect, now: f64) -> bool {
        match effect {
            BannerEffect::Redraw(changed) => return changed,
            BannerEffect::OpenReminder { keyboard } => {
                self.open_note_reminder(now);
                if !keyboard {
                    return true;
                }
            }
            BannerEffect::Click => {}
        }
        if !self.probe {
            crate::sounds::play(
                &self.view.settings,
                vnotch_core::audio::InteractionCue::Click,
            );
        }
        true
    }

    pub(super) fn banner_input(&mut self, msg: &MSG, now: f64, ms: i64) -> Result<Option<bool>> {
        if self.view.notification.is_none() {
            return Ok(None);
        }
        if msg.message == super::BLUR {
            self.release_banner_focus();
            return Ok(None);
        }
        if msg.message == WM_KEYDOWN
            && let Some(effect) = self
                .banner_controls()
                .and_then(|mut input| input.banner_key(msg, now))
        {
            return Ok(Some(self.apply_banner_effect(effect, now)));
        }
        let norm = if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN) {
            super::WindowInput::track_window_leave(self.hwnd)?;
            let norm = self.banner_light_norm(msg, now);
            if self.view.notification.is_none() {
                return Ok(Some(true));
            }
            norm
        } else {
            (0.5, 0.5)
        };
        self.focus_banner(msg)?;
        let effect = self
            .banner_controls()
            .and_then(|mut input| input.banner_pointer(msg, norm, (now, ms)));
        Ok(effect.map(|effect| self.apply_banner_effect(effect, now)))
    }

    fn focus_banner(&mut self, msg: &MSG) -> Result<()> {
        if msg.message == WM_LBUTTONDOWN
            && !self.surface.renderer.notices.has_quota()
            && self
                .view
                .notification
                .as_ref()
                .is_some_and(|banner| !banner.closing())
        {
            super::WindowInput::focus_editor(self.hwnd, true)?;
            self.notifications.focused = true;
        }
        Ok(())
    }
}
