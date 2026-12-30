use crate::Result;
use crate::canvas::{Canvas, Target, WHITE, pixel_bound, rounded_sdf};
use crate::clock::Clip;
use crate::motion::{Frame, MainView};
use crate::notification::{Banner, Pose};
use crate::render::{Renderer, byte};
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use crate::widgets::NumberFlow;
use image::{GrayImage, RgbaImage};
use vnotch_core::ai_usage::AiQuotaAlert;
use vnotch_core::i18n::LocaleService;
use vnotch_core::notify::{BannerMetrics, BannerMetricsInput, compute_banner_metrics};
use vnotch_rust::sys::m05::AppNotificationEventPayload as Message;

const TITLE_HEIGHT: f64 = 17.303_333;
const BODY_HEIGHT: f64 = 17.0;
const ICON_COLUMN: f64 = 52.0;

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::platform::NotchView;

    #[test]
    fn sentences_keep_line_breaks_links_and_mixed_case() {
        let text = "đã gửi. bạn nhận được chưa?\r\n• đã lưu trên GitHub\n🔔 nhắc lại\niOS 27\nhttps://example.org/aB";
        assert_eq!(
            formatted(text),
            "Đã gửi. Bạn nhận được chưa?\n• Đã lưu trên GitHub\n🔔 Nhắc lại\niOS 27\nhttps://example.org/aB"
        );
        assert_eq!(
            formatted("hello! test@example.net. first_name. @person"),
            "Hello! test@example.net. first_name. @person"
        );
    }

    #[test]
    fn title_only_and_large_messages_have_safe_fallbacks() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let payload = Message {
            normalized_app: "Studio".to_owned(),
            normalized_title: "new message".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            content(&payload, &locale),
            ("Studio".into(), "New message".into())
        );
        let mut font = Font::display(96, Weight::Bold)?;
        let data = Message {
            normalized_body: "Message\n".repeat(150),
            ..payload
        };
        let layout = Layout::measure(&mut font, &locale, &data, ((368.0, 444.0), 260.0))?;
        assert_eq!(layout.title, ["Studio"]);
        assert_eq!(layout.body, [locale.get("notification.new")]);
        Ok(())
    }

    #[test]
    fn notification_fits_narrow_work_area_and_summarizes_when_height_runs_out() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            widget: false,
            island: false,
        })?;
        view.settings.show_system_notifications = true;
        view.settings.auto_dismiss_notifications = true;
        let mut renderer = Renderer::new(144, false)?;
        let message = Message {
            normalized_app: "Studio".into(),
            normalized_title: "Reminder".into(),
            normalized_body: "one\ntwo\nthree\nfour".into(),
            ..Default::default()
        };
        assert!(renderer.notify_in_area(&mut view, &message, (0.0, (320.0, 115.0)))?);
        let frame = view.frame(800.0);
        assert_eq!(frame.width, 320.0);
        assert!(frame.height <= 115.0);
        let layout = &renderer.notices.notice().unwrap().layout;
        assert_eq!(layout.body, [renderer.locale.get("notification.new")]);
        Ok(())
    }

    #[test]
    fn quota_panel_sleeps_until_expiry_and_releases_the_surface() -> Result<()> {
        for (dpi, language) in [(96, "en"), (120, "vi"), (144, "ar")] {
            let island = dpi == 120;
            let mut view = MainView::new(crate::Layout {
                widget: true,
                island,
            })?;
            view.settings.language = language.into();
            let mut renderer = Renderer::new(dpi, island)?;
            renderer.configure(&view.settings);
            let alert = AiQuotaAlert {
                provider: "Codex".into(),
                threshold_percent: 20,
                window: vnotch_core::ai_usage::AiQuotaWindow {
                    label_key: "aiUsage.primary".into(),
                    used_percent: 80.5,
                    duration_minutes: Some(300),
                    resets_at_unix_sec: None,
                    bucket: Some("Codex".into()),
                },
            };
            renderer.notify_quota(&mut view, &[alert], (0.0, 144, false))?;
            for now in [0.0, 125.0, 810.0] {
                let frame = view.frame(now);
                renderer.draw(&frame, &Default::default(), &view)?;
            }
            let banner = view.notification.as_mut().unwrap();
            assert!(!banner.animating());
            assert_eq!(banner.deadline(), Some(5000.0));
            banner.hover(true, 1200.0);
            assert_eq!(banner.deadline(), None);
            banner.hover(false, 3200.0);
            assert_eq!(banner.deadline(), Some(7000.0));
            assert!(view.frame(7000.0).notification.is_some());
            let frame = view.frame(7300.0);
            renderer.draw(&frame, &Default::default(), &view)?;
            assert!(view.notification.is_none() && !renderer.notices.has_quota());
        }
        Ok(())
    }

    #[test]
    fn replacement_keeps_the_hover_pause_and_cancels_compact_feedback() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            widget: true,
            island: false,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        view.settings.show_system_notifications = true;
        view.settings.auto_dismiss_notifications = true;
        view.settings.notification_duration = 3000;
        let message = Message {
            normalized_app: "Studio".into(),
            ..Default::default()
        };
        assert!(view.clipboard_peek(0.0));
        assert!(renderer.notify(&mut view, &message, 100.0)?);
        assert!(view.frame(150.0).peek.is_none());
        let first = view.notification.as_mut().unwrap();
        first.hover(true, 800.0);
        first.set_light((0.25, 0.75));
        assert!(renderer.notify(&mut view, &message, 1400.0)?);
        let replacement = view.frame(1400.0).notification.unwrap();
        assert_eq!(replacement.light_offset, (-0.25, 0.25));
        assert_eq!(replacement.icon_lift, 1.0);
        let banner = view.notification.as_mut().unwrap();
        assert!(banner.hovered());
        assert_eq!(banner.deadline(), None);
        banner.hover(false, 6000.0);
        assert_eq!(banner.deadline(), Some(9000.0));
        Ok(())
    }

    #[test]
    fn early_quota_exit_preserves_staggered_opacity_and_translation() {
        let row = QuotaRow {
            header: None,
            label: String::new(),
            digits: NumberFlow::default(),
            remaining: 19.0,
            color: WHITE,
            y: 6.0,
            delay: 80.0,
        };
        let (y, alpha, _) = row.pose(100.0, None, false);
        assert_eq!(row.pose(100.0, Some(0.0), false), (y, alpha, 1.0));
        assert_eq!(row.pose(120.0, Some(80.0), false).1, 0.0);
        assert_eq!(row.pose(120.0, None, true), (6.0, 1.0, 1.0));
    }

    #[test]
    fn alert_appears_only_on_idle_shell_and_releases_pixels_after_dismissal() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            widget: true,
            island: false,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let message = Message {
            normalized_app: "Studio".into(),
            normalized_title: "hello".into(),
            ..Default::default()
        };
        view.settings.show_system_notifications = false;
        assert!(!renderer.notify(&mut view, &message, 0.0)?);
        view.settings.show_system_notifications = true;
        assert!(renderer.notify(&mut view, &message, 1.0)?);
        let frame = view.frame(802.0);
        renderer.draw(&frame, &Default::default(), &view)?;
        assert_eq!(frame.height, 78.0);
        view.notification.as_mut().unwrap().dismiss(850.0, 0);
        let frame = view.frame(1150.0);
        renderer.draw(&frame, &Default::default(), &view)?;
        assert!(view.notification.is_none() && renderer.notices.notice().is_none());
        view.navigate(NotchView::Media, 1200.0);
        assert!(!renderer.notify(&mut view, &message, 1300.0)?);
        Ok(())
    }

    #[test]
    fn hover_surface_follows_shell_outside_the_scaled_banner_clip() {
        let mut image = RgbaImage::new(200, 80);
        let mut target = Target {
            image: &mut image,
            clip: Clip {
                left: 30,
                top: 12,
                right: 170,
                bottom: 68,
            },
            scale: 1.0,
            origin: (100.0, 12.0),
            opacity: 1.0,
        };
        let pose = Pose {
            shell: (200.0, 80.0, 16.0),
            hover_surface: 0.035,
            scale: 0.96,
            y: -4.0,
            ..Default::default()
        };
        draw_feedback(&mut target, pose, -12.0);
        assert_eq!(target.image.get_pixel(100, 4)[0], 9);
        assert_eq!(target.image.get_pixel(0, 0)[0], 0);
        assert_eq!((target.clip.left, target.clip.top), (30, 12));
    }

    #[test]
    fn hover_light_brightens_around_pointer_and_stays_silent_at_rest() {
        let mut image = RgbaImage::new(200, 80);
        let clip = Clip {
            left: 0,
            top: 0,
            right: 200,
            bottom: 80,
        };
        let mut target = Target {
            image: &mut image,
            clip,
            scale: 1.0,
            origin: (0.0, 0.0),
            opacity: 1.0,
        };
        let rect = [0.0, 0.0, 200.0, 80.0];
        draw_hover_light(&mut target, rect, 16.0, Pose::default());
        assert_eq!(target.image.get_pixel(50, 40).0[0], 0);
        let pose = Pose {
            light_opacity: 0.65,
            light_offset: (-0.25, 0.0),
            ..Pose::default()
        };
        draw_hover_light(&mut target, rect, 16.0, pose);
        let at_cursor = target.image.get_pixel(50, 40).0[0];
        let far_edge = target.image.get_pixel(190, 40).0[0];
        assert!(at_cursor > far_edge && at_cursor >= 20);
        assert_eq!(target.image.get_pixel(0, 0).0[0], 0);
    }
}

fn plain_word(word: &str) -> bool {
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_uppercase()
            || matches!(ch, '/' | '\\' | '@' | '_')
            || ch == '.' && chars.peek().is_some_and(|c| c.is_alphanumeric())
        {
            return false;
        }
    }
    true
}

fn formatted(value: &str) -> String {
    let text = value.trim().replace("\r\n", "\n").replace('\r', "\n");
    let mut output = String::with_capacity(text.len());
    let mut sentence = true;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch == '\n'
            || matches!(ch, '.' | '?' | '!' | '…')
                && chars.peek().is_some_and(|(_, c)| c.is_whitespace())
        {
            sentence = true;
        } else if sentence && (ch.is_alphanumeric() || matches!(ch, '@' | '#' | '/' | '\\' | '_')) {
            sentence = false;
            if ch.is_lowercase()
                && text[index..]
                    .split_whitespace()
                    .next()
                    .is_some_and(plain_word)
            {
                output.extend(ch.to_uppercase());
                continue;
            }
        }
        output.push(ch);
    }
    output
}

fn app_name(message: &Message, locale: &LocaleService) -> String {
    if message.normalized_app.trim().is_empty() {
        locale.get("notification.title")
    } else {
        message.normalized_app.clone()
    }
}

fn content(message: &Message, locale: &LocaleService) -> (String, String) {
    let app = app_name(message, locale);
    let title = message.normalized_title.trim();
    let body = message.normalized_body.trim();
    if title.is_empty() || title.eq_ignore_ascii_case(&app) {
        (app, formatted(body))
    } else if body.is_empty() {
        (app, formatted(title))
    } else {
        (formatted(title), formatted(body))
    }
}

struct Layout {
    title: Vec<String>,
    body: Vec<String>,
    now: String,
    now_width: f64,
    title_height: f64,
    height: f64,
    width: f64,
}

fn wrap(font: &mut Font, text: &str, width: f64, size: f32) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    if !text.is_empty() {
        for line in text.lines() {
            lines.extend(font.wrap_lines(line, width, size)?);
            if lines.len() > 16 {
                break;
            }
        }
    }
    Ok(lines)
}

impl Layout {
    fn measure(
        font: &mut Font,
        locale: &LocaleService,
        message: &Message,
        (limits, max_height): ((f64, f64), f64),
    ) -> Result<Self> {
        let (title, body) = content(message, locale);
        let now = locale.get("notification.now");
        let mut layout = Self::fit(font, (&title, &body), &now, limits)?;
        if layout.height > max_height.min(260.0) {
            layout = Self::fit(
                font,
                (&app_name(message, locale), &locale.get("notification.new")),
                &now,
                limits,
            )?;
        }
        Ok(layout)
    }

    fn fit(
        font: &mut Font,
        (title, body): (&str, &str),
        now: &str,
        (preferred, max): (f64, f64),
    ) -> Result<Self> {
        let now_width = font.label(now, 11.5)?.advance;
        let inset = now_width + 10.0;
        let mut natural = 0.0_f64;
        for (text, em, extra) in [(title, 14.5, inset), (body, 13.0, 0.0)] {
            for line in text.lines() {
                if line.len() > 512 {
                    natural = max;
                    break;
                }
                natural = natural.max(font.label(line, em)?.advance + extra);
            }
        }
        let width = (natural + ICON_COLUMN).ceil().max(preferred).min(max);
        let title = wrap(font, title, (width - ICON_COLUMN - inset).max(1.0), 14.5)?;
        let body = wrap(font, body, (width - ICON_COLUMN).max(1.0), 13.0)?;
        let title_height = TITLE_HEIGHT * f64::from(u32::try_from(title.len())?) + 3.0;
        let body_height = if body.is_empty() {
            0.0
        } else {
            BODY_HEIGHT * f64::from(u32::try_from(body.len())?) + 5.0
        };
        Ok(Self {
            title,
            body,
            now: now.into(),
            now_width,
            title_height,
            height: (title_height + body_height).max(42.0),
            width,
        })
    }
}

struct QuotaRow {
    header: Option<(u32, String)>,
    label: String,
    digits: NumberFlow,
    remaining: f64,
    color: [u8; 3],
    y: f64,
    delay: f64,
}

pub struct QuotaPanel {
    spring: crate::motion::SoftSpring,
    font: Font,
    rows: Vec<QuotaRow>,
    caption: String,
    width: f64,
    height: f64,
    top: f64,
    fps: f64,
    reduced: bool,
}

fn quota_label(alert: &AiQuotaAlert, locale: &LocaleService) -> String {
    let provider = alert.provider.as_str();
    let window = &alert.window;
    let mut label = locale.get(match window.duration_minutes {
        Some(300) => "aiUsage.fiveHour",
        Some(10080) => "aiUsage.sevenDay",
        _ => &window.label_key,
    });
    if let Some(bucket) = window.bucket.as_deref()
        && !bucket.is_empty()
        && !bucket.eq_ignore_ascii_case(provider)
    {
        label.push_str(" · ");
        label.push_str(bucket);
    }
    label
}

impl QuotaRow {
    fn new(
        alert: &AiQuotaAlert,
        locale: &LocaleService,
        decimal: &str,
        (height, index): (f64, usize),
    ) -> Result<Self> {
        let remaining = (100.0 - alert.window.used_percent).clamp(0.0, 100.0);
        let value = format!("{remaining:.1}");
        let number = value
            .strip_suffix(".0")
            .unwrap_or(&value)
            .replace('.', decimal);
        let percent = format!("{number}%");
        let mut digits = NumberFlow::default();
        let separator = decimal.chars().next().unwrap_or('.');
        digits.sync("0%", separator, (0.0, true));
        digits.sync(&percent, separator, (0.0, false));
        Ok(Self {
            header: None,
            label: quota_label(alert, locale),
            digits,
            remaining,
            color: if alert.threshold_percent == 20 {
                [240, 124, 124]
            } else {
                [245, 184, 75]
            },
            y: height + 6.0,
            delay: 50.0 + f64::from(u32::try_from(index.min(5))?) * 30.0,
        })
    }

    fn pose(&self, age: f64, exit: Option<f64>, reduced: bool) -> (f64, f64, f64) {
        use crate::motion::{Curve, mix, progress};
        if reduced {
            return (self.y, 1.0, 1.0);
        }
        let ease = |time, duration| Curve::AppleOut.sample(progress(time, duration));
        let time = age - exit.unwrap_or_default() - self.delay;
        let slide = 4.0 * (1.0 - ease(time, 300.0));
        let alpha = ease(time, 180.0);
        if let Some(t) = exit {
            return (
                self.y + mix(slide, -2.0, ease(t, 160.0)),
                alpha * (1.0 - ease(t, 120.0)),
                1.0,
            );
        }
        (self.y + slide, alpha, ease(time - 45.0, 420.0))
    }

    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        (width, caption): (f64, &str),
        (y, progress, digit_age): (f64, f64, f64),
    ) -> Result<()> {
        canvas.left(&self.label, (0.0, y + 7.75, width - 74.0), (13.0, WHITE))?;
        canvas.left(caption, (0.0, y + 25.4, width - 72.0), (11.5, [179; 3]))?;
        self.digits
            .draw(canvas, (width, y + 16.0, 22.0, self.color), (digit_age, 2))?;
        let bar = y + 42.25;
        canvas.fill([0.0, bar, width, 7.0], 3.5, [64; 3]);
        let width = (width - 1.0) * self.remaining * progress / 100.0;
        if width > 0.0 {
            canvas.fill([0.5, bar + 0.5, width, 6.0], 3.0, self.color);
        }
        Ok(())
    }
}

impl QuotaPanel {
    fn layout(alerts: &[AiQuotaAlert], locale: &LocaleService) -> Result<(Vec<QuotaRow>, f64)> {
        let mut rows = Vec::with_capacity(alerts.len());
        let mut height = 0.0;
        let culture = crate::widgets::calendar_culture(&locale.current_culture());
        let decimal = crate::timer_view::locale_value(
            &culture,
            windows_sys::Win32::Globalization::LOCALE_SDECIMAL,
        )?;
        let mut providers = Vec::new();
        for alert in alerts {
            if !providers.contains(&alert.provider.as_str()) {
                providers.push(alert.provider.as_str());
            }
        }
        for provider in providers {
            let mut header = Some((u32::from(provider == "Claude"), provider.to_owned()));
            if !rows.is_empty() {
                height += 12.0;
            }
            height += 36.0;
            for alert in alerts.iter().filter(|a| a.provider == provider) {
                let mut row = QuotaRow::new(alert, locale, &decimal, (height, rows.len()))?;
                row.header = header.take();
                rows.push(row);
                height += 61.25;
            }
        }
        Ok((rows, height))
    }

    fn new(
        alerts: &[AiQuotaAlert],
        locale: &LocaleService,
        dpi: u32,
        (fps, reduced): (u32, bool),
    ) -> Result<Self> {
        let (rows, height) = Self::layout(alerts, locale)?;
        Ok(Self {
            spring: crate::motion::SoftSpring::new()?,
            rows,
            height,
            font: Font::animated(dpi, Weight::Bold)?,
            caption: locale.get("aiUsage.remaining"),
            width: 0.0,
            top: 0.0,
            fps: f64::from(fps.clamp(1, 60)),
            reduced,
        })
    }

    pub(super) fn draw(&mut self, mut target: Target<'_>, pose: Pose) -> Result<()> {
        draw_feedback(&mut target, pose, 0.0);
        let sample = |time: f64| (time * self.fps / 1000.0).floor() * 1000.0 / self.fps;
        let age = sample(pose.age);
        let exit = pose.exit_age.map(sample);
        let left = target.origin.0 - self.width * pose.scale * 0.5 + pose.x;
        let top = target.origin.1
            + self.top
            + pose.y
            + pose.press_y
            + self.height * 0.2 * (1.0 - pose.scale);
        target.scale *= pose.scale;
        target.origin = (left / pose.scale, top / pose.scale);
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        let icons = crate::usage_view::provider_icons()?;
        let mut rows = QuotaRows {
            rows: &mut self.rows,
            spring: &self.spring,
            caption: &self.caption,
            width: self.width,
            reduced: self.reduced || pose.reduced,
        };
        rows.draw(&mut canvas, (icons, age, exit), pose.alpha)
    }
}

struct QuotaRows<'a> {
    rows: &'a mut [QuotaRow],
    spring: &'a crate::motion::SoftSpring,
    caption: &'a str,
    width: f64,
    reduced: bool,
}

impl QuotaRows<'_> {
    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        (icons, age, exit): (&GrayImage, f64, Option<f64>),
        base_alpha: f64,
    ) -> Result<()> {
        let digit_age = if self.reduced || exit.is_some() {
            500.0
        } else {
            age
        };
        for row in self.rows.iter_mut() {
            let (y, alpha, progress) = row.pose(age, exit, self.reduced);
            let time = age - row.delay;
            if let Some((index, provider)) = &row.header {
                canvas.target.opacity = base_alpha;
                let zoom = if self.reduced {
                    1.0
                } else {
                    self.spring.ease_out(time / 360.0)
                };
                let size = 1.75 * (0.92 + 0.08 * zoom);
                canvas.icon((icons, *index), (14.0, row.y - 28.0), (size, 0.0, WHITE));
                canvas.left(
                    provider,
                    (38.0, row.y - 28.0, self.width - 38.0),
                    (14.0, WHITE),
                )?;
            }
            canvas.target.opacity = base_alpha * alpha;
            row.draw(canvas, (self.width, self.caption), (y, progress, digit_age))?;
        }
        Ok(())
    }
}

pub(super) fn banner_edges(surface: &mut RgbaImage, scale: f64, clip: Clip, rect: [f64; 4]) {
    let [left, top, right, bottom] = rect.map(|v| v * scale);
    let mut shade = |col: u32, row: u32, coverage: f64| {
        let pixel = surface.get_pixel_mut(col, row);
        for value in &mut pixel.0[..3] {
            *value = byte(f64::from(*value) * coverage.clamp(0.0, 1.0));
        }
    };
    if clip.left >= clip.right || clip.top >= clip.bottom {
        return;
    }
    for col in clip.left..clip.right {
        shade(col, clip.top, f64::from(clip.top + 1) - top);
        shade(col, clip.bottom - 1, bottom - f64::from(clip.bottom - 1));
    }
    for row in clip.top..clip.bottom {
        shade(clip.left, row, f64::from(clip.left + 1) - left);
        shade(clip.right - 1, row, right - f64::from(clip.right - 1));
    }
}

fn draw_feedback(target: &mut Target<'_>, pose: Pose, top: f64) {
    if pose.hover_surface <= 1e-4 && pose.light_opacity <= 1e-4 {
        return;
    }
    let (width, height, radius) = pose.shell;
    let saved = target.clip;
    target.clip = Clip {
        left: 0,
        top: 0,
        right: target.image.width(),
        bottom: target.image.height(),
    };
    draw_hover_light(target, [-width * 0.5, top, width, height], radius, pose);
    target.clip = saved;
}

fn hover_light_stop(distance: f64) -> f64 {
    if distance >= 1.0 {
        0.0
    } else if distance <= 0.65 {
        crate::motion::mix(40.0 / 255.0, 8.0 / 255.0, distance / 0.65)
    } else {
        crate::motion::mix(8.0 / 255.0, 0.0, (distance - 0.65) / 0.35)
    }
}

fn hover_light_clip(target: &Target<'_>, [left, top, width, height]: [f64; 4]) -> ([f64; 4], Clip) {
    let scale = target.scale;
    let edges = [
        (left + target.origin.0) * scale,
        (top + target.origin.1) * scale,
        (left + width + target.origin.0) * scale,
        (top + height + target.origin.1) * scale,
    ];
    let clip = Clip {
        left: pixel_bound(edges[0].floor()).max(target.clip.left),
        right: pixel_bound(edges[2].ceil())
            .min(target.clip.right)
            .min(target.image.width()),
        top: pixel_bound(edges[1].floor()).max(target.clip.top),
        bottom: pixel_bound(edges[3].ceil())
            .min(target.clip.bottom)
            .min(target.image.height()),
    };
    (edges, clip)
}

fn draw_hover_light(target: &mut Target<'_>, rect: [f64; 4], radius: f64, pose: Pose) {
    if target.opacity <= 0.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return;
    }
    let (edges, clip) = hover_light_clip(target, rect);
    let span_x = edges[2] - edges[0];
    let span_y = edges[3] - edges[1];
    if span_x <= 0.0 || span_y <= 0.0 {
        return;
    }
    let center_u = 0.5 + pose.light_offset.0;
    let center_v = 0.5 + pose.light_offset.1;
    let corner = radius * target.scale;
    for row in clip.top..clip.bottom {
        let py = f64::from(row) + 0.5;
        let dv = ((py - edges[1]) / span_y - center_v) / 1.1;
        for col in clip.left..clip.right {
            let px = f64::from(col) + 0.5;
            let cov = (0.5 - rounded_sdf((px, py), edges, corner)).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let du = ((px - edges[0]) / span_x - center_u) / 0.38;
            let light = hover_light_stop(du.hypot(dv)) * pose.light_opacity;
            let alpha = (pose.hover_surface + (1.0 - pose.hover_surface) * light) * cov;
            if alpha > 0.0 {
                target.blend((col, row), WHITE, alpha);
            }
        }
    }
}

static BELL_ICON: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn bell_icon() -> Result<&'static GrayImage> {
    if let Some(icon) = BELL_ICON.get() {
        return Ok(icon);
    }
    let bell = image::load_from_memory(include_bytes!("notification-icon.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(80, 80, |x, y| image::Luma([bell.get_pixel(x, y)[3]]));
    Ok(BELL_ICON.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    BELL_ICON.get().is_some()
}

pub struct Panel {
    layout: Layout,
    font: Font,
    ink: [u8; 3],
    logo: Option<RgbaImage>,
    blurred: Option<RgbaImage>,
    pub(super) height: f64,
}

fn present_banner(
    (current, music): (&mut Option<Banner>, &mut crate::compact_music::Music),
    (volume, device): (
        &mut crate::volume::Volume,
        &mut Option<crate::device_notice::Notice>,
    ),
    (mut banner, now): (Banner, f64),
) {
    if let Some(previous) = current.as_ref() {
        banner.inherit_hover(previous, now);
    }
    music.cancel_peek();
    music.cancel_thumbnail_hover(now);
    volume.dismiss();
    *device = None;
    *current = Some(banner);
}

impl Renderer {
    #[cfg(any(test, feature = "frame-compare"))]
    pub fn notify(&mut self, view: &mut MainView, message: &Message, now: f64) -> Result<bool> {
        self.notify_in_area(view, message, (now, (f64::INFINITY, f64::INFINITY)))
    }

    pub fn notify_in_area(
        &mut self,
        view: &mut MainView,
        message: &Message,
        (now, area): (f64, (f64, f64)),
    ) -> Result<bool> {
        let frame = view.frame(now);
        if !view.settings.show_system_notifications || !view.settled_compact() {
            return Ok(false);
        }
        let (layout, radius, duration) = Layout::measure_notification(
            (&self.locale, &view.settings),
            (&frame, self.island, view.reduced()),
            message,
            area,
        )?;
        let height = (layout.height + if duration.is_some() { 11.0 } else { 0.0 }).ceil();
        let target = (
            layout.width + 36.0,
            Frame::initial_bounds(self.island, &view.settings)
                .1
                .max(height + 24.0),
            radius,
        );
        self.notices.show_notice(Panel::new(
            layout,
            height,
            self.dpi,
            &view.settings.accent_color,
        )?);
        let mut banner = Banner::new(&frame, target, duration, now);
        banner.set_reduced(view.reduced());
        present_banner(
            (&mut view.notification, &mut view.music),
            (&mut view.volume, &mut view.device),
            (banner, now),
        );
        Ok(true)
    }

    pub fn notify_quota(
        &mut self,
        view: &mut MainView,
        alerts: &[AiQuotaAlert],
        (now, fps, reduced): (f64, u32, bool),
    ) -> Result<()> {
        let (w, h, r) = Frame::initial_bounds(self.island, &view.settings);
        let width = w.max(380.0);
        let top = if self.island {
            8.0
        } else {
            (h - 6.0).max(14.0)
        };
        let panel = QuotaPanel::new(alerts, &self.locale, self.dpi, (fps, reduced))?;
        let height = h.max(top + panel.height + 10.0);
        let target = (width, height, if self.island { 22.0 } else { r });
        self.notices.show_quota(QuotaPanel {
            top,
            width: width - 36.0,
            ..panel
        });
        let mut banner = Banner::quota(&view.frame(now), target, now);
        banner.set_reduced(reduced);
        present_banner(
            (&mut view.notification, &mut view.music),
            (&mut view.volume, &mut view.device),
            (banner, now),
        );
        Ok(())
    }
}

impl Layout {
    fn banner_metrics(
        (frame, island): (&Frame, bool),
        settings: &vnotch_core::settings::NotchSettings,
        reduced: bool,
        message: &Message,
    ) -> Result<BannerMetrics> {
        let (w, h, r) = Frame::initial_bounds(island, settings);
        Ok(compute_banner_metrics(BannerMetricsInput {
            collapsed_width: w,
            collapsed_height: h,
            expanded_width: frame.expanded_width(),
            corner_radius_collapsed: r,
            corner_radius_expanded: 24.0,
            is_dynamic_island: island,
            reduce_motion: reduced,
            configured_duration_ms: settings.notification_duration,
            title_len: i32::try_from(message.normalized_title.encode_utf16().count())?,
            body_len: i32::try_from(message.normalized_body.encode_utf16().count())?,
            has_newline_in_body: message.normalized_body.contains('\n'),
        }))
    }

    fn measure_notification(
        (locale, settings): (&LocaleService, &vnotch_core::settings::NotchSettings),
        (frame, island, reduced): (&Frame, bool, bool),
        message: &Message,
        area: (f64, f64),
    ) -> Result<(Layout, f64, Option<i32>)> {
        let metrics = Self::banner_metrics((frame, island), settings, reduced, message)?;
        let limits = (
            metrics.target_width - 36.0,
            (frame.expanded_width().max(metrics.target_width).min(area.0) - 36.0).max(0.0),
        );
        let mut font = Font::display(96, Weight::Bold)?;
        let vertical_inset = if settings.auto_dismiss_notifications {
            35.0
        } else {
            24.0
        };
        let layout = Layout::measure(
            &mut font,
            locale,
            message,
            (limits, area.1 - vertical_inset),
        )?;
        let duration = settings
            .auto_dismiss_notifications
            .then_some(metrics.dismiss_duration_ms);
        Ok((layout, metrics.target_corner_radius, duration))
    }
}

impl Panel {
    pub(super) fn placement(
        &self,
        (center, top): (f64, f64),
        (shell_width, shell_height): (f64, f64),
        pose: Pose,
    ) -> (f64, [f64; 4]) {
        let y = top + (shell_height - self.height) * 0.5;
        let pivot_y = y + 0.2 * self.height;
        let clip_y = pivot_y + (top + 12.0 - pivot_y) * pose.scale + pose.y;
        let left = center - shell_width * pose.scale / 2.0 + pose.x;
        let width = shell_width * pose.scale;
        let height = (shell_height - 24.0).max(0.0) * pose.scale;
        (y, [left, clip_y, width, height])
    }

    fn new(layout: Layout, height: f64, dpi: u32, accent: &str) -> Result<Self> {
        Ok(Self {
            layout,
            height,
            font: Font::animated(dpi, Weight::Bold)?,
            ink: SWATCHES
                .iter()
                .find(|s| s.0 == accent)
                .unwrap_or(&SWATCHES[0])
                .2,
            logo: None,
            blurred: None,
        })
    }

    pub fn set_logo(&mut self, logo: RgbaImage) {
        self.logo = Some(crate::shell_icon_cache::crop_icon_padding(logo));
        self.blurred = None;
    }

    fn paint(&mut self, target: Target<'_>, pose: Pose) -> Result<()> {
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        let layout = &self.layout;
        let lift = pose.icon_lift;
        let size = (1.0 + pose.icon_scale_delta) * (1.0 + pose.badge_bounce);
        let center = (21.0, 21.0 - 2.0 * lift);
        let tilt = -pose.tilt.to_radians();
        if let Some(logo) = &self.logo {
            draw_logo(&mut canvas.target, logo, center, (size, tilt));
        } else {
            canvas.icon((bell_icon()?, 0), center, (1.6 * size, tilt, self.ink));
        }
        draw_text(&mut canvas, layout, pose.scale)?;
        if let Some(progress) = pose.progress {
            draw_progress(&mut canvas, layout, pose, progress);
        }
        Ok(())
    }
}

fn draw_progress(canvas: &mut Canvas<'_>, layout: &Layout, pose: Pose, progress: f64) {
    let h = 3.0 + 1.5 * pose.icon_lift;
    let width = layout.width - 4.0;
    let top = layout.height + 9.5 - h / 2.0;
    canvas.fill([2.0, top, width, h], h / 2.0, [31; 3]);
    canvas.target.opacity *= 1.0 - 0.35 * pose.progress_dim;
    canvas.fill([2.0, top, width * progress, h], h / 2.0, [165; 3]);
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Spring zoom is in the range 0.96..=1.0"
)]
fn draw_text(canvas: &mut Canvas<'_>, layout: &Layout, zoom: f64) -> Result<()> {
    let mut y = if layout.body.is_empty() {
        (layout.height - layout.title_height) / 2.0
    } else {
        0.0
    };
    let em = zoom as f32;
    let time = (
        layout.width - layout.now_width / 2.0,
        y + layout.title_height / 2.0,
    );
    canvas.label(&layout.now, time, (11.5 * em, [168, 168, 178]))?;
    let title = (14.5 * em, WHITE);
    for line in &layout.title {
        draw_line(canvas, line, y + 14.806_666_667, title)?;
        y += TITLE_HEIGHT;
    }
    y += 5.0;
    let body = (13.0 * em, [216, 216, 222]);
    for line in &layout.body {
        draw_line(canvas, line, y + 13.376_666_667, body)?;
        y += BODY_HEIGHT;
    }
    Ok(())
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "The phase is always a fraction of a pixel"
)]
fn draw_line(
    canvas: &mut Canvas<'_>,
    line: &str,
    baseline: f64,
    style: (f32, [u8; 3]),
) -> Result<()> {
    let target = &mut canvas.target;
    let x = (target.origin.0 + ICON_COLUMN) * target.scale;
    let frac = (x - x.floor()) as f32;
    let label = canvas.font.positioned(line, style.0, frac)?;
    let center = (x.floor() + label.advance * 0.5) / target.scale - target.origin.0;
    let y = baseline - label.baseline / target.scale;
    target.draw_label(label, (center, y), style.1)
}

fn draw_logo(
    target: &mut Target<'_>,
    logo: &RgbaImage,
    center: (f64, f64),
    (scale, tilt): (f64, f64),
) {
    if logo.as_raw().is_empty() {
        return;
    }
    let max_dim = f64::from(logo.width().max(logo.height()));
    let extent = 40.0 * scale * target.scale;
    let draw_w = extent * f64::from(logo.width()) / max_dim;
    let draw_h = extent * f64::from(logo.height()) / max_dim;
    let cx = (target.origin.0 + center.0) * target.scale;
    let cy = (target.origin.1 + center.1) * target.scale;
    let (sin, cos) = tilt.sin_cos();
    let pad = extent * if tilt.abs() > 1e-6 { 0.575 } else { 0.5 };
    let start_y = pixel_bound((cy - pad).floor()).max(target.clip.top);
    let end_y = pixel_bound((cy + pad).ceil()).min(target.clip.bottom);
    let start_x = pixel_bound((cx - pad).floor()).max(target.clip.left);
    let end_x = pixel_bound((cx + pad).ceil()).min(target.clip.right);
    for row in start_y..end_y {
        let dy = f64::from(row) + 0.5 - cy;
        for col in start_x..end_x {
            let dx = f64::from(col) + 0.5 - cx;
            let u = (dx * cos + dy * sin) / draw_w + 0.5;
            let v = (dy * cos - dx * sin) / draw_h + 0.5;
            if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                let (rgb, alpha) = crate::shell_icon_cache::sample_rgba_bilinear(logo, u, v);
                if alpha > 0.0 {
                    target.blend((col, row), rgb, alpha);
                }
            }
        }
    }
}

impl Panel {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Measured dimensions are bounded by the compact panel and DPI"
    )]
    fn snapshot(&mut self, scale: f64, pose: Pose) -> Result<()> {
        let right = ((self.layout.width + 20.0) * scale).ceil() as u32;
        let bottom = ((self.height + 20.0) * scale).ceil() as u32;
        let mut buffer = RgbaImage::new(right, bottom);
        self.paint(
            Target {
                image: &mut buffer,
                clip: Clip {
                    left: 0,
                    top: 0,
                    right,
                    bottom,
                },
                scale,
                origin: (10.0, 10.0),
                opacity: 1.0,
            },
            Pose { scale: 1.0, ..pose },
        )?;
        self.blurred = Some(image::imageops::fast_blur(
            &buffer,
            (scale * 10.0 / 3.0) as f32,
        ));
        Ok(())
    }

    pub fn draw(&mut self, mut target: Target<'_>, pose: Pose, blur_enabled: bool) -> Result<()> {
        draw_feedback(&mut target, pose, (self.height - pose.shell.1) * 0.5);
        if pose.alpha <= 0.0 {
            return Ok(());
        }
        let blur = if blur_enabled { pose.blur } else { 0.0 };
        if blur > 0.0 && self.blurred.is_none() {
            self.snapshot(target.scale, pose)?;
        }
        let (cx, top) = target.origin;
        let scale = target.scale;
        let x = cx - self.layout.width * pose.scale / 2.0 + pose.x;
        let y = top + pose.y + self.height * 0.2 * (1.0 - pose.scale) + pose.press_y;
        target.origin = (x / pose.scale, y / pose.scale);
        target.opacity = pose.alpha * (1.0 - blur);
        target.scale = scale * pose.scale;
        if blur > 0.0
            && let Some(snapshot) = &self.blurred
        {
            draw_blur(&mut target, snapshot, pose.alpha * blur, pose.scale);
        } else if blur == 0.0 {
            self.blurred = None;
        }
        self.paint(target, pose)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clipped origin and finite positive DPI scale"
)]
fn draw_blur(target: &mut Target<'_>, snapshot: &RgbaImage, alpha: f64, zoom: f64) {
    let left = (target.origin.0 - 10.0) * target.scale;
    let top = (target.origin.1 - 10.0) * target.scale;
    let width = f64::from(snapshot.width()) * zoom;
    let height = f64::from(snapshot.height()) * zoom;
    for row in target.clip.top..target.clip.bottom {
        let v = ((f64::from(row) + 0.5 - top) / height) as f32;
        for col in target.clip.left..target.clip.right {
            let u = ((f64::from(col) + 0.5 - left) / width) as f32;
            if let Some(pixel) = image::imageops::sample_bilinear(snapshot, u, v) {
                let dst = target.image.get_pixel_mut(col, row);
                for channel in 0..3 {
                    let background = f64::from(dst[channel]);
                    let coverage = f64::from(pixel[channel]) * alpha / 255.0;
                    dst[channel] = byte(background + (255.0 - background) * coverage);
                }
            }
        }
    }
}
