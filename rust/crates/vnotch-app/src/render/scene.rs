use super::cache::{TrayShellCache, TrayShellKey};
use super::calendar::{self, CalendarPass};
use super::chrome::ChromePainter;
use super::cover::CoverPainter;
use super::overlays::OverlayPass;
use super::panels::PanelPass;
use super::privacy::PrivacyLayer;
use super::redraw::{StaticRedraw, StaticScene};
use super::shell::ShellPainter;
use super::spectrum::SpectrumLayer;
use super::{Renderer, WIDTH, media_content_width, playback};
use crate::canvas::Color;
use crate::motion::{Frame, MainView};
use crate::widgets::Widgets;
use windows_sys::Win32::Foundation::SYSTEMTIME;

pub(super) struct Scene<'a> {
    pub(super) frame: &'a Frame,
    pub(super) time: &'a SYSTEMTIME,
    pub(super) view: &'a MainView,
    pub(super) top: f64,
}

impl Scene<'_> {
    pub(super) fn draw(&self, renderer: &mut Renderer) -> crate::Result<()> {
        let Self {
            frame,
            top,
            time,
            view,
        } = *self;
        let idle = Widgets::prepare_idle(&mut renderer.widgets, renderer.dpi, (frame, time), view)?;
        if !renderer.style.glass_enabled(renderer.glass.as_ref())
            && SpectrumLayer::bind(renderer).redraw(frame, &view.music, &view.playback.artwork)?
        {
            return Ok(());
        }
        let scene = (!calendar::widgets_active(renderer.widgets.as_ref(), frame.now))
            .then(|| StaticScene::new(frame, time, view))
            .flatten();
        if !renderer.style.glass_enabled(renderer.glass.as_ref())
            && renderer.style.active_fill == [0; 3]
            && scene.is_some()
            && renderer.cache.previous == scene
        {
            return StaticRedraw::bind(renderer).draw(
                frame,
                (top, time),
                (media_content_width(frame, view), &view.playback),
            );
        }
        renderer.cache.invalidate_scene();
        if PrivacyLayer::bind(renderer).redraw(frame, top, idle.is_some()) {
            renderer.cache.tray_shell = None;
            return Ok(());
        }
        if self.redraw_tray_interior(renderer)? {
            return Ok(());
        }
        self.draw_full(renderer, scene, idle)
    }

    fn draw_full(
        &self,
        renderer: &mut Renderer,
        scene: Option<StaticScene>,
        idle: Option<(Color, f64)>,
    ) -> crate::Result<()> {
        let Self { frame, top, .. } = *self;
        renderer.cache.tray_shell = None;
        renderer.cache.clear_previous_shell(&mut renderer.surface);
        renderer.active_clip =
            (!renderer.style.glass_enabled(renderer.glass.as_ref())).then(|| {
                super::viewport::Viewport::from_renderer(renderer).shell_clip_bounds(frame, top)
            });
        let result = self.draw_layers(renderer, idle.map_or(0.0, |(_, alpha)| alpha));
        renderer.active_clip = None;
        result?;
        ShellPainter::bind(renderer).shell(frame, top);
        let _overlay = renderer.has_composed_glass().then(crate::canvas::GlassOverlay::begin);
        self.draw_foreground(renderer, idle)?;
        self.capture_tray_shell(renderer);
        if !renderer
            .panels
            .timer
            .as_ref()
            .is_some_and(|page| page.animating(frame.now))
            && !calendar::widgets_active(renderer.widgets.as_ref(), frame.now)
        {
            renderer.cache.previous = scene;
        }
        Ok(())
    }

    fn draw_foreground(
        &self,
        renderer: &mut Renderer,
        idle: Option<(Color, f64)>,
    ) -> crate::Result<()> {
        let Self {
            frame, top, view, ..
        } = *self;
        let ink = renderer.style.compact_ink;
        if playback::labels_over_fill(renderer, frame) {
            playback::compact_labels(renderer, frame, (top, Some(ink)), view)?;
        }
        if let Some((plain_ink, alpha)) = idle {
            let color = if renderer.style.liquid_glass {
                ink
            } else {
                plain_ink
            };
            CalendarPass::bind(renderer).idle_widgets(frame, (color, alpha))?;
        }
        PrivacyLayer::bind(renderer).draw(frame, top, idle.is_some());
        Ok(())
    }

    fn capture_tray_shell(&self, renderer: &mut Renderer) {
        let Self {
            frame, top, view, ..
        } = *self;
        renderer.cache.tray_shell = TrayShellKey::new(
            (
                super::viewport::Viewport::from_renderer(renderer),
                &renderer.style,
            ),
            (
                renderer.style.glass_enabled(renderer.glass.as_ref()),
                renderer.dpi,
            ),
            (frame, &view.tray),
        )
        .and_then(|key| {
            TrayShellCache::capture(
                super::viewport::Viewport::from_renderer(renderer),
                frame,
                top,
                key,
            )
        });
    }

    fn redraw_tray_interior(&self, renderer: &mut Renderer) -> crate::Result<bool> {
        let Self {
            frame, top, view, ..
        } = *self;
        if !self.tray_cache_matches(renderer) {
            return Ok(false);
        }
        let Some(cache) = renderer.cache.tray_shell.take() else {
            return Ok(false);
        };
        cache.clear_region(&mut renderer.surface);
        let draw_res = (|| -> crate::Result<()> {
            PanelPass::bind(renderer).tray_panel(frame, top, view)?;
            if frame.nav_alpha > 0.0 {
                ChromePainter::bind(renderer).draw(frame, top, view.tray.width)?;
            }
            Ok(())
        })();
        if let Err(err) = draw_res {
            renderer.cache.tray_shell = Some(cache);
            return Err(err);
        }
        cache.finish_alpha(&mut renderer.surface, (frame, top), renderer.scale);
        if !cache.edge_rows.is_empty() {
            ShellPainter::bind(renderer).plain_shell_rows(
                (frame, top),
                &cache.columns,
                &cache.edge_rows,
            );
        }
        renderer.dirty = cache.damage();
        renderer.cache.tray_shell = Some(cache);
        Ok(true)
    }

    fn tray_cache_matches(&self, renderer: &Renderer) -> bool {
        let Self { frame, view, .. } = *self;
        let Some(key) = TrayShellKey::new(
            (
                super::viewport::Viewport::from_renderer(renderer),
                &renderer.style,
            ),
            (
                renderer.style.glass_enabled(renderer.glass.as_ref()),
                renderer.dpi,
            ),
            (frame, &view.tray),
        ) else {
            return false;
        };
        renderer
            .cache
            .tray_shell
            .as_ref()
            .is_some_and(|c| c.key == key)
    }

    fn draw_layers(&self, renderer: &mut Renderer, idle: f64) -> crate::Result<()> {
        let Self { frame, top, .. } = *self;
        let ink = renderer
            .glass
            .as_ref()
            .and_then(|_| crate::glass::text_ink(frame, idle, renderer.style.compact_ink));
        let glass = renderer.style.glass_enabled(renderer.glass.as_ref());
        let shadow_alpha = if glass && renderer.style.enable_shadow {
            crate::glass::content_shadow_alpha(frame)
        } else {
            0.
        };
        if shadow_alpha > 0. || (glass && frame.handoff.is_some()) {
            {
                let _overlay = crate::canvas::GlassOverlay::begin();
                self.draw_content(renderer)?;
            }
            let left = (f64::from(WIDTH) - frame.width) * 0.5;
            let clip = super::viewport::Viewport::from_renderer(renderer).clip(
                left,
                top,
                (frame.width, frame.height),
            );
            renderer
                .content_shadow
                .capture(&renderer.surface, clip, renderer.scale)?;
            ShellPainter::bind(renderer).paint_glass_backdrop(frame, top, ink);

            renderer.content_shadow.compose(
                &mut renderer.surface,
                clip,
                (renderer.scale, shadow_alpha),
            );
            return Ok(());
        }
        ShellPainter::bind(renderer).paint_glass_backdrop(frame, top, ink);
        let _overlay = renderer.has_composed_glass().then(crate::canvas::GlassOverlay::begin);
        self.draw_content(renderer)
    }

    fn draw_content(&self, renderer: &mut Renderer) -> crate::Result<()> {
        let Self {
            frame,
            top,
            time,
            view,
        } = *self;
        if frame.content_alpha > 0.0 {
            playback::media_layer(renderer, frame, time, view)?;
        }
        PanelPass::bind(renderer).draw_panels(frame, time, view)?;
        if frame.nav_alpha > 0.0 {
            ChromePainter::bind(renderer).draw(frame, top, view.tray.width)?;
        }
        OverlayPass::bind(renderer).notification(frame, top, view.settings.enable_blur_effects)?;
        playback::compact_music(renderer, frame, top, view)?;
        if let Some(flying) = frame.flying_cover {
            CoverPainter::bind(renderer).draw_flying_cover(
                flying,
                (top, frame.pin, frame.transport.pin_scale),
                view.playback.artwork.current.as_ref(),
            );
        }
        self.draw_status_overlays(renderer)?;
        if let Some((alpha, blur_dip)) = frame.handoff {
            let viewport = super::viewport::Viewport::from_renderer(renderer);
            renderer.scratch.apply_handoff(
                (&mut renderer.surface, viewport),
                frame,
                (top, (alpha, blur_dip)),
            );
        }
        Ok(())
    }

    fn draw_status_overlays(&self, renderer: &mut Renderer) -> crate::Result<()> {
        let Self {
            frame, top, view, ..
        } = *self;
        OverlayPass::bind(renderer).draw_volume(frame, top, &view.playback.artwork)?;
        if let Some(badge) =
            OverlayPass::bind(renderer).draw_device(frame, top, view.device.as_ref())?
        {
            ChromePainter::bind(renderer).draw_charge_battery(
                badge.placement,
                badge.bounds,
                badge.alpha,
            )?;
        }
        if let Some(ring) = frame.focus_ring {
            ChromePainter::bind(renderer).draw_focus_ring(ring, top);
        }
        Ok(())
    }
}
