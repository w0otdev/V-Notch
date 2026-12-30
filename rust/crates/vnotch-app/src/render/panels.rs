use super::WIDTH;
use super::layers::composite_scaled_layer;
use super::scratch::RenderScratch;
use super::viewport::Viewport;
use crate::canvas::Target;
use crate::mixer_view::MixerView;
use crate::motion::{Frame, MainView};
use crate::timer_view::TimerView;
use crate::widgets::Content;
use image::RgbaImage;
use windows_sys::Win32::Foundation::SYSTEMTIME;

#[derive(Default)]
pub(super) struct PagePanels {
    pub(super) timer: Option<TimerView>,
    pub(super) camera: Option<crate::camera_view::CameraView>,
    pub(super) usage: Option<crate::usage_view::UsageView>,
    pub(super) notes: Option<crate::notes_view::View>,
    pub(super) mixer: Option<MixerView>,
}

impl PagePanels {
    pub(super) fn clear_localized(&mut self, tray: &mut Option<crate::tray_view::TrayView>) {
        self.timer = None;
        *tray = None;
        self.camera = None;
        self.usage = None;
        self.mixer = None;
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        self.timer.as_ref().is_some_and(|page| page.animating(now))
            || self.usage.as_ref().is_some_and(|page| page.animating(now))
    }

    pub(super) fn sync_notes(
        &mut self,
        notes: &mut crate::notes::Notes,
        now: f64,
        (dpi, locale): (u32, &vnotch_core::i18n::LocaleService),
    ) -> crate::Result<()> {
        if self.notes.is_none() {
            self.notes = Some(crate::notes_view::View::new(dpi)?);
        }
        if let Some(page) = &mut self.notes {
            page.sync(notes, locale, now)?;
        }
        Ok(())
    }
}

pub(super) struct PanelPass<'a> {
    scratch: &'a mut RenderScratch,
    panels: &'a mut PagePanels,
    tray: &'a mut Option<crate::tray_view::TrayView>,
    surface: &'a mut RgbaImage,
    viewport: Viewport,
    dpi: u32,
    locale: &'a vnotch_core::i18n::LocaleService,
    glass: bool,
}

impl<'a> PanelPass<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            glass: renderer.style.glass_enabled(renderer.glass.as_ref()),
            dpi: renderer.dpi,
            locale: &renderer.locale,
            surface: &mut renderer.surface,
            panels: &mut renderer.panels,
            scratch: &mut renderer.scratch,
            tray: &mut renderer.tray,
        }
    }

    pub(super) fn draw_panels(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> crate::Result<()> {
        let top = self.viewport.shell_top(frame);
        let collapsing = frame.aux_collapse_delta.abs() > 1e-6 || frame.aux_collapse_y.abs() > 1e-6;
        if collapsing {
            return self.draw_scaled_panels(frame, (top, time), view);
        }
        self.draw(frame, (top, time), view)
    }

    fn draw_scaled_panels(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> crate::Result<()> {
        self.scratch.prepare_panel(self.surface.dimensions());
        let saved_clip = self.viewport.active_clip.take();
        let panel_clip = self.viewport.scaled_panels_clip(frame, top);
        self.viewport.active_clip = Some(panel_clip);
        std::mem::swap(self.surface, &mut self.scratch.panel_scratch);
        let result = self.draw(frame, (top, time), view);
        std::mem::swap(self.surface, &mut self.scratch.panel_scratch);
        self.viewport.active_clip = saved_clip;
        self.scratch.panel_scratch_dirty = Some(panel_clip);
        result?;
        let zoom = (1.0 + frame.aux_collapse_delta).clamp(0.5, 1.5);
        let pivot = (
            f64::from(WIDTH) * 0.5 * self.viewport.scale,
            (top + frame.height * 0.5) * self.viewport.scale,
        );
        let dy = frame.aux_collapse_y * self.viewport.scale;
        let clip = self.viewport.clip(
            (f64::from(WIDTH) - frame.width) * 0.5,
            top,
            (frame.width, frame.height),
        );
        composite_scaled_layer(
            (self.surface, &self.scratch.panel_scratch),
            clip,
            (pivot, zoom, dy),
            &mut self.scratch.scaled_columns,
        );
        Ok(())
    }

    fn draw(
        &mut self,
        frame: &Frame,
        (top, time): (f64, &SYSTEMTIME),
        view: &MainView,
    ) -> crate::Result<()> {
        if frame.timer_alpha > 0.0 || frame.completion_ms.is_some() {
            self.timer_panel(frame, time, view)?;
        }
        if frame.notes_alpha > 0.0 {
            self.notes_panel(frame, top, view)?;
        }
        if frame.mixer_alpha > 0.0 {
            self.mixer_panel(frame, top, &view.mixer)?;
        }
        if frame.tray_alpha > 0.0 {
            self.tray_panel(frame, top, view)?;
        }
        if frame.camera_alpha > 0.0 {
            self.camera_panel(frame, top, view)?;
        }
        if frame.usage_alpha > 0.0 {
            self.usage_panel(frame, top, view)?;
        } else if let Some(panel) = &mut self.panels.usage {
            panel.clear_animations();
        }
        Ok(())
    }

    fn timer_panel(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> crate::Result<()> {
        if self.panels.timer.is_none() {
            self.panels.timer = Some(TimerView::new(self.dpi, self.locale)?);
        }
        if frame.timer_alpha > 0.0 {
            self.draw_timer_page(frame, time, view)?;
        }
        if let Some(ms) = frame.completion_ms {
            let top = if self.viewport.island { 8.0 } else { 0.0 };
            let left = f64::from(WIDTH) / 2.0 - frame.width / 2.0;
            let clip = self.viewport.clip(left, top, (frame.width, frame.height));
            let glass = self.glass;
            let Some(page) = &mut self.panels.timer else {
                return Ok(());
            };
            let target = Target {
                clip,
                image: self.surface,
                origin: (left, top),
                scale: self.viewport.scale,
                opacity: 1.0 - (1.0 - (ms / 220.0).min(1.0)).powi(2),
            };
            page.completion(target, (frame, &view.completion_actions, glass), ms)?;
        }
        Ok(())
    }

    fn draw_timer_page(
        &mut self,
        frame: &Frame,
        time: &SYSTEMTIME,
        view: &MainView,
    ) -> crate::Result<()> {
        let top = if self.viewport.island { 8.0 } else { 0.0 };
        let center = f64::from(WIDTH) / 2.0;
        let left = center - frame.width / 2.0;
        let size = (
            (frame.width - 40.0).max(0.0),
            (frame.height - 48.0).max(0.0),
        );
        let clip = self
            .viewport
            .clip(left + frame.timer_x + 20.0, top + 34.0, size);
        let Some(page) = &mut self.panels.timer else {
            return Ok(());
        };
        let (dy, zoom) = frame.timer_restart.unwrap_or((0.0, 1.0));
        let dy = dy + frame.timer_y;
        let target = Target {
            clip,
            image: self.surface,
            origin: (
                (center + frame.timer_x) / zoom - 300.0,
                (top + dy + 188.0) / zoom - 188.0,
            ),
            scale: self.viewport.scale * zoom,
            opacity: frame.timer_alpha,
        };
        let content = Content {
            view,
            frame,
            time,
            locale: self.locale,
        };
        page.draw(target, &content)
    }

    fn mixer_panel(
        &mut self,
        frame: &Frame,
        top: f64,
        mixer: &crate::mixer::Mixer,
    ) -> crate::Result<()> {
        let center = f64::from(WIDTH) / 2.0 + frame.mixer_x;
        let clip = self.viewport.clip(
            center - frame.width / 2.0 + 19.0,
            top + 40.0,
            (frame.width - 38.0, frame.height - 54.0),
        );
        if self.panels.mixer.is_none() {
            self.panels.mixer = Some(MixerView::new(self.dpi, self.locale)?);
        }
        if let Some(page) = &mut self.panels.mixer {
            let target = Target {
                clip,
                image: self.surface,
                origin: (center - 360.0, top),
                scale: self.viewport.scale,
                opacity: frame.mixer_alpha,
            };
            page.draw(target, mixer, frame.mixer_time)?;
        }
        Ok(())
    }

    fn notes_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> crate::Result<()> {
        let center = f64::from(WIDTH) * 0.5 + frame.notes_x;
        let clip = self.viewport.clip(
            center - frame.width * 0.5,
            top + 32.0,
            (frame.width, (frame.height - 40.0).max(0.0)),
        );
        if self.panels.notes.is_none() {
            self.panels.notes = Some(crate::notes_view::View::new(self.dpi)?);
        }
        if let Some(page) = &mut self.panels.notes {
            let target = Target {
                image: self.surface,
                clip,
                scale: self.viewport.scale,
                origin: (center - crate::notes_view::SIZE.0 * 0.5, top),
                opacity: frame.notes_alpha,
            };
            page.draw(target, (view, self.locale), frame.now)?;
        }
        Ok(())
    }

    pub(super) fn tray_panel(
        &mut self,
        frame: &Frame,
        top: f64,
        view: &MainView,
    ) -> crate::Result<()> {
        let center = f64::from(WIDTH) / 2.0 + frame.tray_x;
        let clip = self.viewport.clip(
            center - frame.width / 2.0 + 8.0,
            top,
            (frame.width - 16.0, frame.height - 8.0),
        );
        if self.tray.is_none() {
            *self.tray = Some(crate::tray_view::TrayView::new(self.dpi, self.locale)?);
        }
        if let Some(page) = self.tray.as_mut() {
            let target = Target {
                origin: (center - view.tray.width / 2.0, top),
                scale: self.viewport.scale,
                clip,
                image: self.surface,
                opacity: frame.tray_alpha,
            };
            page.draw(target, view, frame)?;
        }
        Ok(())
    }

    fn camera_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> crate::Result<()> {
        let left = (f64::from(WIDTH) - 488.0) / 2.0 + frame.camera_x;
        let height = (frame.height - 52.0).max(0.0);
        let clip = self.viewport.clip(left, top + 36.0, (488.0, height));
        if self.panels.camera.is_none() {
            self.panels.camera = Some(crate::camera_view::CameraView::new(self.dpi, self.locale)?);
        }
        if let Some(panel) = &mut self.panels.camera {
            let zoom = 1.0 + frame.camera_scale_delta;
            let target = Target {
                clip,
                image: self.surface,
                origin: (
                    (left + 244.0) / zoom - 244.0,
                    (top + 36.0 + height * 0.5) / zoom - height * 0.5,
                ),
                scale: self.viewport.scale * zoom,
                opacity: frame.camera_alpha,
            };
            panel.draw(target, view, frame)?;
        }
        Ok(())
    }

    fn usage_panel(&mut self, frame: &Frame, top: f64, view: &MainView) -> crate::Result<()> {
        let left = (f64::from(WIDTH) - 480.0) / 2.0 + frame.usage_x;
        let clip = self.viewport.clip(left, top, (480.0, frame.height));
        if self.panels.usage.is_none() {
            self.panels.usage = Some(crate::usage_view::UsageView::new(self.dpi, self.locale)?);
        }
        if let Some(panel) = &mut self.panels.usage {
            let zoom = 1.0 + frame.usage_scale_delta;
            let pivot_y = 2.0 + (frame.height - 10.0) * 0.5;
            let target = Target {
                clip,
                image: self.surface,
                origin: (
                    (left + 240.0) / zoom - 240.0,
                    (top + pivot_y) / zoom - pivot_y,
                ),
                scale: self.viewport.scale * zoom,
                opacity: frame.usage_alpha,
            };
            panel.draw(target, frame, view, self.locale)?;
        }
        Ok(())
    }
}
