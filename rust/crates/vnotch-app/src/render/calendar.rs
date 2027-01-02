use super::atlas::Tile;
use super::fonts::RenderFonts;
use super::tiles::TilePainter;
use super::{HEIGHT, WIDTH};
use crate::canvas::Target;
use crate::clock::{ClockCanvas, ClockFace};
use crate::motion::{Frame, MainView};
use crate::widgets::Content;
use windows_sys::Win32::Foundation::SYSTEMTIME;

pub(super) struct MediaCalendar {
    pub(super) clock: ClockFace,
    pub(super) month_offset: f64,
    pub(super) month_width: f64,
}

impl MediaCalendar {
    pub(super) fn new() -> crate::Result<Self> {
        Ok(Self {
            clock: ClockFace::new(92.0, true)?,
            month_offset: 0.0,
            month_width: 27.0,
        })
    }
}

pub(super) struct CalendarPass<'a> {
    tiles: TilePainter<'a>,
    calendar: &'a mut MediaCalendar,
    widgets: &'a mut Option<crate::widgets::Widgets>,
    fonts: &'a mut RenderFonts,
    locale: &'a vnotch_core::i18n::LocaleService,
    greeting_text: &'a mut Option<String>,
    dpi: u32,
}

impl<'a> CalendarPass<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            tiles: TilePainter::new(
                super::viewport::Viewport::from_renderer(renderer),
                renderer.style.glass_enabled(renderer.glass.as_ref()),
                &mut renderer.surface,
                &mut renderer.scratch.sample_columns,
            ),
            calendar: &mut renderer.calendar,
            widgets: &mut renderer.widgets,
            fonts: &mut renderer.fonts,
            locale: &renderer.locale,
            greeting_text: &mut renderer.cache.greeting_text,
            dpi: renderer.dpi,
        }
    }

    pub(super) fn idle_widgets(
        &mut self,
        frame: &Frame,
        (ink, alpha): (crate::canvas::Color, f64),
    ) -> crate::Result<()> {
        let top = self.tiles.viewport.shell_top(frame);
        let restore_y = frame.completion_restore.map_or(0.0, |r| r.y);
        let center = f64::from(WIDTH) / 2.0;
        let reserved = if frame.privacy.is_some() { 32.0 } else { 0.0 };
        let clip = self.tiles.viewport.clip(
            center - frame.width / 2.0 + 8.0,
            top,
            (frame.width - 16.0 - reserved, frame.height),
        );
        let target = Target {
            clip,
            image: self.tiles.surface,
            origin: (
                center - reserved * 0.5,
                top + restore_y + frame.height / 2.0,
            ),
            scale: self.tiles.viewport.scale,
            opacity: frame.idle_alpha * alpha,
        };
        crate::widgets::Widgets::get(self.widgets, self.dpi)?.compact(target, frame, ink)
    }

    fn month_label(
        &mut self,
        center: (f64, f64),
        transform: (f64, f64),
        content: &Content<'_>,
    ) -> crate::Result<()> {
        let (scale, opacity) = transform;
        let (x, y) = center;
        let time = content.time;
        if self.locale.current_language() == "en" {
            self.calendar.month_offset = 0.0;
            self.calendar.month_width = 27.0;
            self.tiles.tile(
                Tile::month(time.wMonth.clamp(1, 12), scale),
                center,
                opacity,
            );
            return Ok(());
        }
        let origin = (x - 13.5 * crate::motion::liquid_axes(scale).0, y);
        let target = Target {
            clip: self
                .tiles
                .viewport
                .clip(origin.0 - 2.0, y - 15.0, (60.0, 30.0)),
            image: self.tiles.surface,
            origin,
            scale: self.tiles.viewport.scale,
            opacity,
        };
        let (offset, width) =
            crate::widgets::Widgets::get(self.widgets, self.dpi)?.month(target, content, scale)?;
        self.calendar.month_offset = offset;
        self.calendar.month_width = width;
        Ok(())
    }

    pub(super) fn draw_widget_day(
        &mut self,
        center: (f64, f64),
        (scale, opacity): (f64, f64),
        day: u16,
    ) -> crate::Result<()> {
        const DAYS: [&str; 31] = [
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
            "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30",
            "31",
        ];
        let clip = self
            .tiles
            .viewport
            .clip(center.0 - 24.0, center.1 - 14.0, (48.0, 28.0));
        let font = self.fonts.media(self.dpi)?;
        let text = DAYS[usize::from(day.clamp(1, 31) - 1)];
        let mut target = Target {
            clip,
            image: self.tiles.surface,
            origin: (0.0, 0.0),
            scale: self.tiles.viewport.scale,
            opacity,
        };
        let label = font.label(text, 16.5)?;
        target.draw_label_scaled(label, center, (scale, [255; 3]))
    }

    fn draw_clock_month_day(
        &mut self,
        (left, y, motion_offset): (f64, f64, f64),
        (scale, opacity): (f64, f64),
        content: &Content<'_>,
    ) -> crate::Result<f64> {
        let (sx, sy) = crate::motion::liquid_axes(scale);
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * sx + motion_offset;
        self.month_label((x(338.5), y - 10.0 * sy), (scale, opacity), content)?;
        let day_x = x(325.0 + self.calendar.month_width * 0.5);
        self.draw_widget_day((day_x, y + 11.0 * sy), (scale, opacity), content.time.wDay)?;
        Ok(((325.0 + self.calendar.month_width + 6.0) - 364.0).clamp(0.0, 24.0))
    }

    pub(super) fn draw_media_widget(
        &mut self,
        (frame, time, view): (&Frame, &SYSTEMTIME, &MainView),
        (left, base_y): (f64, f64),
        (base_scale, opacity): (f64, f64),
    ) -> crate::Result<()> {
        let hover = self
            .widgets
            .as_ref()
            .map_or_default(|w| w.hover.pose(frame.now));
        let widget_opacity = opacity * view.playback.lyrics.widget_reveal_alpha(frame.now);
        if widget_opacity > 0.001 && view.has_widget() {
            let widget_pose = (
                (left, base_y + hover.offset_y),
                (base_scale * hover.scale, widget_opacity),
            );
            let content = Content {
                view,
                frame,
                time,
                locale: self.locale,
            };
            self.draw_right_widget(&content, widget_pose)?;
            self.draw_widget_greeting(
                (
                    left,
                    base_y + 33.0 * crate::motion::liquid_axes(base_scale).1,
                ),
                (base_scale, widget_opacity * hover.greeting_opacity),
                (view.visible_widget(), &view.widget_motion),
            )?;
        }
        Ok(())
    }

    fn draw_right_widget(
        &mut self,
        content: &Content<'_>,
        ((left, y), (scale, opacity)): ((f64, f64), (f64, f64)),
    ) -> crate::Result<()> {
        let view = content.view;
        let (motion, mode) = (&view.widget_motion, view.visible_widget());
        let (sx, sy) = crate::motion::liquid_axes(scale);
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * sx + motion.offset;
        let opacity = opacity * motion.opacity;
        if mode == "clock" {
            self.month_label((x(338.5), y), (scale, opacity), content)?;
            self.media_clock(
                (x(412.0 + self.calendar.month_offset), y),
                (scale, opacity),
                content.time,
            );
            return Ok(());
        }
        let shift = if matches!(mode, "wordclock" | "digitalclock") {
            let pos = (left, y, motion.offset);
            self.draw_clock_month_day(pos, (scale, opacity), content)?
        } else {
            0.0
        };
        let target = Target {
            clip: self
                .tiles
                .viewport
                .clip(x(318.0), y - 48.0 * sy, (144.0 * sx, 96.0 * sy)),
            image: self.tiles.surface,
            origin: (x(322.0), y),
            scale: self.tiles.viewport.scale,
            opacity,
        };
        let widgets = crate::widgets::Widgets::get(self.widgets, self.dpi)?;
        widgets.set_now(content.frame.now);
        widgets.expanded(target, content, (scale, shift))
    }

    fn draw_widget_greeting(
        &mut self,
        (left, y): (f64, f64),
        (scale, opacity): (f64, f64),
        (mode, motion): (&str, &crate::widgets::WidgetMotion),
    ) -> crate::Result<()> {
        let alpha = opacity * motion.opacity * (153.0 / 255.0);
        if !matches!(mode, "calendar" | "digitalclock") || alpha <= 0.001 {
            return Ok(());
        }
        let (sx, sy) = crate::motion::liquid_axes(scale);
        let x = |offset: f64| left + 395.925 + (offset - 395.925) * sx + motion.offset;
        let clip = self
            .tiles
            .viewport
            .clip(x(320.0), y - 10.0 * sy, (142.0 * sx, 20.0 * sy));
        let text = self
            .greeting_text
            .get_or_insert_with(|| self.locale.get("greeting.enjoyDay"))
            .as_str();
        let font = self.fonts.media(self.dpi)?;
        let target = Target {
            clip,
            image: self.tiles.surface,
            origin: (0.0, 0.0),
            scale: self.tiles.viewport.scale,
            opacity: alpha,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        if mode == "digitalclock" {
            RenderFonts::draw_digital_greeting(&mut canvas, text, (x(410.0), x(458.0), y), scale)
        } else {
            RenderFonts::draw_calendar_greeting(&mut canvas, text, (x(370.0), x(458.0), y), scale)
        }
    }

    fn media_clock(
        &mut self,
        (cx, y): (f64, f64),
        (scale, opacity): (f64, f64),
        time: &SYSTEMTIME,
    ) {
        let date = Tile::date(time.wDay.clamp(1, 31), scale);
        let center = (
            cx + self.calendar.clock.radius * 0.56 * crate::motion::liquid_axes(scale).0,
            y,
        );
        self.tiles.tile(date, center, opacity);
        let mut canvas = ClockCanvas {
            clip: self
                .tiles
                .viewport
                .clip(0.0, 0.0, (f64::from(WIDTH), f64::from(HEIGHT))),
            image: self.tiles.surface,
            center: (
                cx * self.tiles.viewport.scale,
                y * self.tiles.viewport.scale,
            ),
            scale: scale * self.tiles.viewport.scale,
            opacity,
        };
        self.calendar.clock.paint(&mut canvas, time);
    }
}

pub(super) fn widgets_active(widgets: Option<&crate::widgets::Widgets>, now: f64) -> bool {
    widgets.is_some_and(|w| {
        let pose = w.hover.pose(now);
        w.animating(now) || (pose.scale - 1.0).abs() > 1e-6 || pose.offset_y.abs() > 1e-6
    })
}
