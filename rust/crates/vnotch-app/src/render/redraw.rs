use super::WIDTH;
use super::atlas::Tile;
use super::calendar::MediaCalendar;
use super::fonts::RenderFonts;
use super::shadow::hover_glow;
use super::shell_rows::apply_opaque_glow;
use super::tiles::TilePainter;
use super::viewport::union_dirty;
use crate::canvas::Target;
use crate::clock::{Clip, ClockCanvas, ClockFace};
use crate::media::TRACK_WIDTH;
use crate::motion::{Frame, MainView};
use crate::text::Font;
use crate::timer::Control;
use image::RgbaImage;
use vnotch_core::platform::NotchView;
use vnotch_core::power::TICKS_PER_SECOND;
use vnotch_rust::sys::m07::noise::NoiseSnapshot;
use vnotch_rust::sys::m10::TransportAction;
use windows_sys::Win32::Foundation::SYSTEMTIME;

#[derive(PartialEq)]
pub(super) struct StaticScene {
    frame: Frame,
    date: [u16; 3],
    controls: Option<(NoiseSnapshot, bool, i64, f64)>,
    cover_revision: u64,
    media: (u64, i64, f64, Option<TransportAction>),
}

impl StaticScene {
    fn ineligible(frame: &Frame, view: &MainView) -> bool {
        let timer = &view.timer;
        (frame.page == NotchView::Timer && view.settings.clock_page_style != "analog")
            || (frame.page == NotchView::Media
                && (view.settings.expanded_widget != "clock"
                    || view.playback.lyrics.active()
                    || frame.lyrics_blend > 0.0
                    || view.widget_motion.animating()
                    || view.widget_motion.offset != 0.))
            || frame.completion_ms.is_some()
            || frame.completion_restore.is_some()
            || frame.idle_shimmer.is_some()
            || frame.focus_ring.is_some()
            || frame.handoff.is_some()
            || frame.flying_cover.is_some()
            || frame.island_morph.is_some()
            || frame.shell_bounce_delta.abs() > 1e-6
            || frame.media_y.abs() > 1e-6
            || frame.timer_y.abs() > 1e-6
            || frame.collapse_waves.is_some()
            || timer.held != Control::None
            || timer.input().is_some()
            || view.playback.artwork.animating()
            || view.playback.artwork.pending_blur_active()
    }

    pub(super) fn new(frame: &Frame, time: &SYSTEMTIME, view: &MainView) -> Option<Self> {
        if Self::ineligible(frame, view) {
            return None;
        }
        let timer = &view.timer;
        let controls =
            if frame.page == NotchView::Timer && frame.timer_alpha >= 1.0 && frame.width >= 600.0 {
                let state = timer.state();
                let seconds = state.remaining_ticks / TICKS_PER_SECOND;
                let progress = (state.progress * 354.0 * 16.0).round();
                Some((timer.noise, state.is_running, seconds, progress))
            } else if frame.widget
                && frame.content_alpha >= 1.0
                && frame.widget_alpha >= 1.0
                && frame.timer_alpha <= 0.0
            {
                None
            } else {
                return None;
            };
        let mut normalized = without_timestamps(*frame);
        normalized.transport.text = [crate::media::TextRowPose::default(); 2];
        normalized.transport.text_animating = false;
        Some(Self {
            frame: normalized,
            date: [time.wYear, time.wMonth, time.wDay],
            controls,
            media: view.playback.key(),
            cover_revision: view.playback.artwork.revision,
        })
    }
}

pub(super) fn without_timestamps(mut frame: Frame) -> Frame {
    frame.now = 0.0;
    frame.timer.extra.now = 0.0;
    frame.usage.now = 0.0;
    if let Some(vol) = &mut frame.volume {
        vol.now = 0.0;
    }
    frame
}

#[derive(Default)]
pub(super) struct TextStrip {
    pub(super) origin: (f64, f64),
    pub(super) clip: Clip,
    pub(super) raw: Vec<[u8; 4]>,
    pub(super) text: [crate::media::TextRowPose; 2],
}

impl TextStrip {
    pub(super) fn needs_redraw(&self, text: &[crate::media::TextRowPose; 2]) -> bool {
        !self.raw.is_empty() && self.text != *text
    }

    pub(super) fn shade_clip(
        &self,
        surface: &mut RgbaImage,
        frame: &Frame,
        (top, scale): (f64, f64),
    ) {
        let clip = self.clip;
        let stride = surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / scale - top;
            let start = row as usize * stride + clip.left as usize;
            for (col, pixel) in (clip.left..clip.right).zip(&mut pixels[start..start + width]) {
                let x = (f64::from(col) + 0.5) / scale - f64::from(WIDTH) / 2.0;
                apply_opaque_glow(pixel, hover_glow(frame, x, y));
            }
        }
    }

    fn draw_row(
        target: &mut Target<'_>,
        font: &mut Font,
        (text, out_text): (&str, Option<&str>),
        (size, y_off, ink, pose): (f32, f64, [u8; 3], crate::media::TextRowPose),
    ) -> crate::Result<()> {
        let base_opacity = target.opacity;
        if let Some(out) = pose.outgoing
            && let Some(prev) = out_text
            && out.alpha > 0.001
        {
            target.opacity = base_opacity * out.alpha;
            let label = font.label(prev, size)?;
            let cx = label.advance / (2.0 * target.scale) + out.x;
            target.draw_label_faded(label, ((cx, y_off), out.fade), ink)?;
        }
        if !text.is_empty() && pose.incoming.alpha > 0.001 {
            target.opacity = base_opacity * pose.incoming.alpha;
            let label = font.label(text, size)?;
            let cx = label.advance / (2.0 * target.scale) + pose.incoming.x;
            target.draw_label_faded(label, ((cx, y_off), pose.incoming.fade), ink)?;
        }
        target.opacity = base_opacity;
        Ok(())
    }

    pub(super) fn draw_rows(
        target: &mut Target<'_>,
        font: &mut Font,
        player: &crate::media::Playback,
        pose: &crate::media::TransportPose,
    ) -> crate::Result<()> {
        let p = pose.palette;
        for (idx, size, offset, ink) in
            [(0, 14.0, 9.35, p.title_ink), (1, 11.0, 31.56, p.artist_ink)]
        {
            Self::draw_row(
                target,
                font,
                (player.display_text(idx), player.outgoing_text(idx)),
                (size, offset, ink, pose.text[idx]),
            )?;
        }
        Ok(())
    }

    pub(super) fn draw_times(
        target: &mut Target<'_>,
        font: &mut Font,
        (position, duration): (&str, &str),
        pose: &crate::media::TransportPose,
    ) -> crate::Result<()> {
        let time_y = 76.0 + 3.0 * pose.seek_hover;
        let ink = crate::motion::blend_rgb(pose.palette.time_ink, [255; 3], 0.35 * pose.seek_hover);
        let scale = 1.0 + 0.22 * pose.seek_hover;
        for (text, right) in [(position, false), (duration, true)] {
            if text.is_empty() {
                continue;
            }
            if (scale - 1.0).abs() <= 1e-6 {
                let label = font.label(text, 10.5)?;
                let half = label.advance / (2.0 * target.scale);
                let cx = if right { TRACK_WIDTH - half } else { half };
                target.draw_label(label, (cx, time_y), ink)?;
            } else {
                let label = font.projected_ref(text, 10.5, (0.0, scale, scale))?;
                let half = label.advance / (2.0 * target.scale);
                let cx = if right { TRACK_WIDTH - half } else { half };
                target.draw_label(label, (cx, time_y), ink)?;
            }
        }
        Ok(())
    }

    pub(super) fn capture(
        &mut self,
        surface: &RgbaImage,
        (origin, clip): ((f64, f64), Clip),
        text: [crate::media::TextRowPose; 2],
    ) {
        self.origin = origin;
        self.clip = clip;
        self.text = text;
        self.raw.clear();
        let width = (clip.right - clip.left) as usize;
        let height = (clip.bottom - clip.top) as usize;
        self.raw.reserve_exact(width * height);
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_raw().as_chunks::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride + clip.left as usize;
            for px in &pixels[start..start + width] {
                self.raw.push([px[0], px[1], px[2], 255]);
            }
        }
    }

    pub(super) fn restore(&self, surface: &mut RgbaImage) {
        let clip = self.clip;
        let stride = surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for (i, row) in (clip.top..clip.bottom).enumerate() {
            let start = row as usize * stride + clip.left as usize;
            pixels[start..start + width].copy_from_slice(&self.raw[i * width..(i + 1) * width]);
        }
    }
}

#[derive(Default)]
pub(super) struct Dial {
    pub(super) raw: Vec<[u8; 4]>,
    pub(super) shaded: Vec<[u8; 4]>,
}

impl Dial {
    pub(super) fn layout(
        frame: &Frame,
        (top, island): (f64, bool),
        (content_width, month_offset): (f64, f64),
    ) -> (f64, f64, f64) {
        if frame.page == NotchView::Timer {
            (f64::from(WIDTH) / 2.0 - 205.0, top + 129.0, 150.0)
        } else {
            let y = top + frame.content_y + if island { 3.5 } else { 0.0 } + 80.5;
            let x = (f64::from(WIDTH) - content_width) / 2.0 + 412.0 + month_offset;
            (x, y, 92.0)
        }
    }

    pub(super) fn paint(
        &mut self,
        canvas: &mut ClockCanvas<'_>,
        (face, time): (&ClockFace, &SYSTEMTIME),
        (frame, top): (&Frame, f64),
    ) {
        if self.raw.is_empty() {
            face.dial(canvas);
            self.capture(canvas, frame, top);
        }
        face.hands(canvas, time);
        self.shade_hands(canvas, frame, top);
    }

    pub(super) fn restore(&self, surface: &mut RgbaImage, clip: Clip) {
        let stride = surface.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for (i, row) in (clip.top..clip.bottom).enumerate() {
            let start = row as usize * stride + clip.left as usize;
            let line = &mut pixels[start..start + width];
            if self.raw.is_empty() {
                line.fill([0; 4]);
            } else {
                line.copy_from_slice(&self.raw[i * width..(i + 1) * width]);
            }
        }
    }

    fn shade_hands(&self, canvas: &mut ClockCanvas<'_>, frame: &Frame, top: f64) {
        let clip = canvas.clip;
        let stride = canvas.image.width() as usize;
        let width = (clip.right - clip.left) as usize;
        let (pixels, _) = canvas.image.as_mut().as_chunks_mut::<4>();
        let cache = self
            .raw
            .chunks_exact(width)
            .zip(self.shaded.chunks_exact(width));
        for (row, (raw, lit)) in (clip.top..clip.bottom).zip(cache) {
            let y = (f64::from(row) + 0.5) / canvas.scale - top;
            let start = row as usize * stride + clip.left as usize;
            let line = &mut pixels[start..start + width];
            for (col, ((pixel, base), shaded)) in
                (clip.left..clip.right).zip(line.iter_mut().zip(raw).zip(lit))
            {
                if pixel == base {
                    *pixel = *shaded;
                } else {
                    let x = (f64::from(col) + 0.5) / canvas.scale - f64::from(WIDTH) / 2.0;
                    apply_opaque_glow(pixel, hover_glow(frame, x, y));
                }
            }
        }
    }

    pub(super) fn capture(&mut self, canvas: &ClockCanvas<'_>, frame: &Frame, top: f64) {
        let clip = canvas.clip;
        let count = (clip.right - clip.left) as usize * (clip.bottom - clip.top) as usize;
        self.raw.reserve_exact(count);
        self.shaded.reserve_exact(count);
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / canvas.scale - top;
            for col in clip.left..clip.right {
                let mut pixel = canvas.image.get_pixel(col, row).0;
                self.raw.push(pixel);
                let x = (f64::from(col) + 0.5) / canvas.scale - f64::from(WIDTH) / 2.0;
                apply_opaque_glow(&mut pixel, hover_glow(frame, x, y));
                self.shaded.push(pixel);
            }
        }
    }
}

pub(super) struct StaticRedraw<'a> {
    tiles: TilePainter<'a>,
    calendar: &'a MediaCalendar,
    timer: Option<&'a crate::timer_view::TimerView>,
    dirty: &'a mut Clip,
    dial: &'a mut Dial,
    text_strip: &'a mut TextStrip,
    fonts: &'a mut RenderFonts,
    dpi: u32,
}

impl<'a> StaticRedraw<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            tiles: TilePainter::new(
                super::viewport::Viewport::from_renderer(renderer),
                renderer.style.glass_enabled(renderer.glass.as_ref()),
                &mut renderer.surface,
                &mut renderer.scratch.sample_columns,
            ),
            calendar: &renderer.calendar,
            timer: renderer.panels.timer.as_ref(),
            dirty: &mut renderer.dirty,
            dial: &mut renderer.cache.dial,
            text_strip: &mut renderer.cache.text_strip,
            fonts: &mut renderer.fonts,
            dpi: renderer.dpi,
        }
    }

    pub(super) fn draw(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        (width, player): (f64, &crate::media::Playback),
    ) -> crate::Result<()> {
        self.redraw_clock(frame, (top, time), width);
        if frame.page == NotchView::Media && self.text_strip.needs_redraw(&frame.transport.text) {
            self.redraw_media_text(frame, top, player)?;
        }
        Ok(())
    }

    fn redraw_clock(&mut self, frame: &Frame, (top, time): (f64, &SYSTEMTIME), width: f64) {
        let is_timer = frame.page == NotchView::Timer;
        let (cx, cy, size) = Dial::layout(
            frame,
            (top, self.tiles.viewport.island),
            (width, self.calendar.month_offset),
        );
        *self.dirty = self
            .tiles
            .viewport
            .clip(cx - size / 2.0, cy - size / 2.0, (size, size));
        self.dial.restore(self.tiles.surface, *self.dirty);
        if self.dial.raw.is_empty() && !is_timer {
            let date = Tile::date(time.wDay.clamp(1, 31), 1.0);
            let center = (cx + self.calendar.clock.radius * 0.56, cy);
            self.tiles.tile(date, center, 1.0);
        }
        let face = if let Some(page) = self.timer.filter(|_| is_timer) {
            &page.clock
        } else {
            &self.calendar.clock
        };
        let mut canvas = ClockCanvas {
            image: self.tiles.surface,
            clip: *self.dirty,
            center: (
                cx * self.tiles.viewport.scale,
                cy * self.tiles.viewport.scale,
            ),
            scale: self.tiles.viewport.scale,
            opacity: 1.0,
        };
        self.dial.paint(&mut canvas, (face, time), (frame, top));
    }

    fn redraw_media_text(
        &mut self,
        frame: &Frame,
        top: f64,
        player: &crate::media::Playback,
    ) -> crate::Result<()> {
        let clip = self.text_strip.clip;
        let origin = self.text_strip.origin;
        self.text_strip.restore(self.tiles.surface);
        let font = self.fonts.media(self.dpi)?;
        let mut target = Target {
            image: self.tiles.surface,
            origin,
            scale: self.tiles.viewport.scale,
            clip,
            opacity: 1.0,
        };
        TextStrip::draw_rows(&mut target, font, player, &frame.transport)?;
        if frame.glow > 0.0 {
            self.text_strip
                .shade_clip(self.tiles.surface, frame, (top, self.tiles.viewport.scale));
        }
        self.text_strip.text = frame.transport.text;
        *self.dirty = union_dirty(*self.dirty, clip);
        Ok(())
    }
}
