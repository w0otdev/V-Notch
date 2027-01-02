mod atlas;
mod backdrop;
mod cache;
mod calendar;
mod chrome;
mod content_shadow;
mod cover;
mod fonts;
mod glass_rows;
mod labels;
mod layers;
mod lyrics;
mod overlays;
mod panels;
mod playback;
mod privacy;
mod redraw;
mod sampling;
mod scene;
mod scratch;
mod shadow;
mod shell;
mod shell_rows;
mod spectrum;
mod tiles;
mod transport;
mod viewport;

pub(crate) use atlas::{MainAtlas, main_atlas, nav_icon, network_header_icons};

#[cfg(test)]
pub(crate) use atlas::{main_atlas_initialized, network_header_initialized};

use crate::clock::Clip;
use crate::motion::{Frame, MainView};
use cache::RenderCache;
use calendar::MediaCalendar;
use content_shadow::ContentShadow;
use fonts::RenderFonts;
use image::RgbaImage;
use overlays::NoticePanels;
use panels::PagePanels;
use scratch::RenderScratch;
use shell::{ShellPainter, ShellStyle};
use viewport::Viewport;
use vnotch_core::platform::NotchView;
use windows_sys::Win32::Foundation::SYSTEMTIME;

pub const WIDTH: u32 = 984;
pub const HEIGHT: u32 = 416;

pub struct Renderer {
    cache: RenderCache,
    fonts: RenderFonts,
    scratch: RenderScratch,
    glass: Option<crate::glass::Plate>,
    style: ShellStyle,
    content_shadow: ContentShadow,
    pub(super) locale: vnotch_core::i18n::LocaleService,
    pub(super) notices: NoticePanels,
    battery: Option<crate::battery_view::Glyphs>,
    controls: [Option<f64>; 5],
    pub dirty: Clip,
    active_clip: Option<Clip>,
    panels: PagePanels,
    pub tray: Option<super::tray_view::TrayView>,
    widgets: Option<crate::widgets::Widgets>,
    lyrics: Option<crate::lyrics_view::View>,
    volume: Option<crate::volume_view::View>,
    pub(super) dpi: u32,
    calendar: MediaCalendar,
    pub surface: RgbaImage,
    scale: f64,
    pub(super) island: bool,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Coordinates and alpha are clipped to the finite surface and byte range"
)]
pub(super) fn byte(value: f64) -> u8 {
    (value + 0.5) as u8
}

impl Renderer {
    pub fn new(dpi: u32, island: bool) -> super::Result<Self> {
        Ok(Self {
            content_shadow: ContentShadow::default(),
            glass: None,
            style: ShellStyle::default(),
            cache: RenderCache::default(),
            fonts: RenderFonts::default(),
            scratch: RenderScratch::new(),
            battery: None,
            controls: super::settings_editor::control_offsets(
                &vnotch_core::settings::NotchSettings::default(),
            ),
            locale: vnotch_core::i18n::LocaleService::new(&[]),
            active_clip: None,
            dirty: Clip::default(),
            calendar: MediaCalendar::new()?,
            panels: PagePanels::default(),
            tray: None,
            widgets: None,
            notices: NoticePanels::default(),
            lyrics: None,
            volume: None,
            dpi,
            surface: RgbaImage::new(WIDTH * dpi / 96, HEIGHT * dpi / 96),
            scale: f64::from(dpi) / 96.0,
            island,
        })
    }

    pub(crate) fn live_glass(&self) -> bool {
        self.style.backdrop_access() == crate::glass::GlassAccess::Live
    }

    pub(crate) fn refresh_glass_access(&mut self) {
        let access = crate::glass::GlassAccess::system();
        if self.style.glass_access != access {
            self.style.glass_access = access;
            self.set_glass(None);
            self.cache.invalidate_overlays();
        }
    }

    pub fn set_glass(&mut self, plate: Option<crate::glass::Plate>) {
        self.replace_glass(plate);
    }

    pub(crate) fn replace_glass(
        &mut self,
        plate: Option<crate::glass::Plate>,
    ) -> Option<crate::glass::Plate> {
        let plate = plate.filter(|_| self.live_glass());
        if self.glass.is_none() && plate.is_none() {
            return None;
        }
        if plate.is_none() {
            self.content_shadow = ContentShadow::default();
        }
        self.cache.previous = None;
        self.cache.invalidate_overlays();
        std::mem::replace(&mut self.glass, plate)
    }

    pub fn align_glass(&mut self, request: &crate::glass::worker::Request) {
        if let Some(plate) = &mut self.glass {
            plate.align(request);
        }
    }

    pub(crate) fn has_composed_glass(&self) -> bool {
        self.glass.as_ref().and_then(crate::glass::Plate::composition_frame).is_some()
    }

    pub(crate) fn materialize_glass(&mut self) -> crate::Result<()> {
        if let Some(plate) = &mut self.glass {
            plate.materialize()?;
            self.cache.invalidate_overlays();
        }
        Ok(())
    }

    pub(crate) fn composition(&self, frame: &Frame, mirrored: bool) -> Option<crate::glass::ComposedGlass> {
        let plate = self.glass.as_ref()?;
        let viewport = Viewport::from_renderer(self);
        let island = viewport.island_t(frame);
        let radius = frame.radius.min(frame.width.min(frame.height) * 0.5);
        let shape = crate::glass::GlassShape {
            size: (frame.width, frame.height),
            center_x: f64::from(WIDTH) * 0.5,
            top: viewport.shell_top(frame),
            scale: self.scale,
            radii: (radius * island.clamp(0., 1.), radius),
            power: plate.power,
        };
        let surface = crate::glass::GlassSurface::Notch { glow: frame.glow, mirrored };
        plate.compose(shape, surface, self.style.enable_shadow)
    }

    pub fn configure(&mut self, data: &vnotch_core::settings::NotchSettings) {
        use super::settings_editor::control_offsets;
        self.style.configure_glass(data);
        if !self.style.liquid_glass {
            self.set_glass(None);
        }
        self.cache
            .configure(self.style.liquid_glass, self.surface.dimensions());
        if let Some(tray) = &mut self.tray {
            tray.invalidate_theme();
        }
        self.island = data.enable_dynamic_island_mode;
        self.controls = control_offsets(data);
        self.style.configure_appearance(data);
        if self.locale.current_language() != data.language {
            self.locale.set_language(&data.language);
            self.cache.clear_localized_text();
            self.lyrics = None;
            self.notices.clear_device();
            self.panels.clear_localized(&mut self.tray);
        }
    }

    pub fn trim_settled_compact(&mut self, view: &MainView) {
        if !view.settled_compact() {
            return;
        }
        self.panels = PagePanels::default();
        self.tray = None;
        self.cache.tray_shell = None;
        self.lyrics = None;
        if !view.volume.dragging() && view.volume.active_ticks().is_none() {
            self.volume = None;
        }
        if !view.privacy.animating() {
            self.cache.privacy_base = None;
        }
        if view.notification.is_none() {
            self.notices.clear_banner();
        }
        if view.device.is_none() {
            self.notices.clear_device();
        }
        if !view.playback.active() {
            self.cache.blurred_covers = [None, None];
        }
        self.scratch
            .trim_idle(view.playback.active() || view.music.active() || view.preview_music);
        self.cache.trim_idle();
        if !self.style.glass_enabled(self.glass.as_ref()) && self.content_shadow.ink.capacity() > 0
        {
            self.content_shadow = ContentShadow::default();
        }
        self.fonts.trim_idle();
    }

    pub fn draw_greeting(
        &mut self,
        frame: &Frame,
        startup: &mut crate::greeting::Startup,
        now: f64,
        settings: &vnotch_core::settings::NotchSettings,
    ) -> crate::Result<()> {
        self.cache.begin_greeting(&mut self.surface);
        if let Some(panel) = startup.panel_mut() {
            let image = panel.draw(self.dpi, settings, now)?;
            let left = (self.surface.width() - image.width()) / 2;
            layers::blit_subimage(&mut self.surface, (left, 0), image);
            let bounds = Clip {
                left,
                top: 0,
                right: left + image.width(),
                bottom: image.height(),
            };
            self.dirty = self
                .cache
                .last_bounds
                .map_or(bounds, |old| viewport::union_dirty(old, bounds));
            self.cache.last_bounds = Some(bounds);
        } else {
            ShellPainter::bind(self).draw_greeting(frame, startup, now);
        }
        Ok(())
    }

    pub fn draw(&mut self, frame: &Frame, time: &SYSTEMTIME, view: &MainView) -> super::Result<()> {
        if self.style.liquid_glass {
            self.style.compact_ink = match self.style.glass_access {
                crate::glass::GlassAccess::Contrast { ink, .. } => ink,
                _ => crate::canvas::WHITE,
            };
        }
        self.notices.sync_device_panel(
            self.dpi,
            &self.locale,
            view.device.as_ref().map(|d| &d.content),
        )?;
        let top = Viewport::from_renderer(self).shell_top(frame);
        scene::Scene {
            frame,
            time,
            view,
            top,
        }
        .draw(self)?;
        if view.settled_compact() && frame.is_settled_compact() {
            if frame.privacy.is_none() {
                self.cache.privacy_base = None;
            }
            if frame.volume.is_none()
                && !view.volume.dragging()
                && view.volume.active_ticks().is_none()
            {
                self.volume = None;
            }
            self.trim_settled_compact(view);
        }
        Ok(())
    }

    pub(super) fn widgets_mut(&mut self) -> Option<&mut crate::widgets::Widgets> {
        self.widgets.as_mut()
    }

    pub(super) fn widgets_animating(&self, now: f64) -> bool {
        self.widgets.as_ref().is_some_and(|w| w.animating(now)) || self.panels.animating(now)
    }

    #[cfg(test)]
    pub fn usage_hit(&self, point: (f64, f64)) -> Option<crate::usage_view::Action> {
        self.panels.usage.as_ref()?.hit(point)
    }

    pub fn notes_page_mut(&mut self) -> Option<&mut crate::notes_view::View> {
        self.panels.notes.as_mut()
    }

    pub fn notes_page(&self) -> Option<&crate::notes_view::View> {
        self.panels.notes.as_ref()
    }

    pub fn sync_notes(&mut self, notes: &mut crate::notes::Notes, now: f64) -> super::Result<()> {
        self.panels.sync_notes(notes, now, (self.dpi, &self.locale))
    }

    pub fn usage_buttons(&self) -> &[(crate::canvas::Rect, crate::usage_view::Action)] {
        self.panels
            .usage
            .as_ref()
            .map_or(&[], |page| page.buttons.as_slice())
    }

    pub fn usage_button_slot(&self, index: usize) -> Option<usize> {
        self.panels.usage.as_ref()?.button_slot(index)
    }

    pub fn usage_hit_index(&self, point: (f64, f64)) -> Option<(usize, crate::usage_view::Action)> {
        self.panels.usage.as_ref()?.hit_index(point)
    }

    pub fn timer_input_position(
        &mut self,
        timer: &crate::timer::Timer,
        x: f64,
    ) -> super::Result<usize> {
        let Some(page) = &mut self.panels.timer else {
            return Ok(0);
        };
        page.input_position(timer, x, self.scale)
    }
}

pub(crate) fn media_content_width(frame: &Frame, view: &MainView) -> f64 {
    if !view.running()
        && frame.page == NotchView::Media
        && frame.shell_bounce_delta.abs() <= 1e-6
        && frame.width > 0.0
    {
        frame.width
    } else {
        frame.expanded_width()
    }
}

#[cfg(test)]
mod shadow_tests;

#[cfg(test)]
mod text_strip_tests;

#[cfg(test)]
mod cold_start_tests;

#[cfg(test)]
mod view_switch_perf_tests;
