use super::atlas::{FULL_BRIGHT_ICON, Tile, update_icon_shape};
use super::fonts::RenderFonts;
use super::layers::{blur_rgba_layer, composite_over, composite_scaled_patch};
use super::scratch::RenderScratch;
use super::tiles::TilePainter;
use super::viewport::Viewport;
use super::{WIDTH, nav_icon, network_header_icons};
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;
use vnotch_core::platform::NotchView;

pub(super) struct ChromePainter<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    scratch: &'a mut RenderScratch,
    fonts: &'a mut RenderFonts,
    battery: &'a mut Option<crate::battery_view::Glyphs>,
    controls: &'a [Option<f64>; 5],
    dpi: u32,
    glass: bool,
}

impl<'a> ChromePainter<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            glass: renderer.style.glass_enabled(renderer.glass.as_ref()),
            dpi: renderer.dpi,
            controls: &renderer.controls,
            surface: &mut renderer.surface,
            scratch: &mut renderer.scratch,
            fonts: &mut renderer.fonts,
            battery: &mut renderer.battery,
        }
    }

    pub(super) fn draw_focus_ring(&mut self, ring: crate::motion::FocusRing, top: f64) {
        let [x, y, w, h] = ring.rect;
        let clip = self
            .viewport
            .clip(x - 3.0, top + y - 3.0, (w + 6.0, h + 6.0));
        let Ok(font) = self.fonts.media(self.dpi) else {
            return;
        };
        let target = Target {
            image: self.surface,
            clip,
            origin: (0.0, top),
            scale: self.viewport.scale,
            opacity: 0.9,
        };
        let mut canvas = crate::canvas::Canvas { target, font };
        crate::menu_motion::draw_curved_rim(
            &mut canvas,
            [x, y, w, h],
            (ring.radius, 1.5),
            (crate::canvas::WHITE, 0.9),
        );
    }

    fn tile_painter(&mut self) -> TilePainter<'_> {
        TilePainter::new(
            self.viewport,
            self.glass,
            self.surface,
            &mut self.scratch.sample_columns,
        )
    }

    pub(super) fn draw(&mut self, frame: &Frame, top: f64, tray_width: f64) -> crate::Result<()> {
        let center = f64::from(WIDTH) / 2.0;
        let left = center - frame.width / 2.0;
        let right = center + frame.width / 2.0;
        let raised = frame.controls.raised.is_some_and(|i| i < 4);
        if !raised {
            self.status(frame, top, right)?;
        }
        self.nav_tabs(frame, left, top);
        self.settings(frame, top, (right, tray_width));
        if raised {
            self.status(frame, top, right)?;
        }
        Ok(())
    }

    pub(super) fn nav_tabs(&mut self, frame: &Frame, left: f64, top: f64) {
        let active = match frame.page {
            NotchView::Secondary => 1,
            NotchView::Timer => 2,
            NotchView::AudioMixer => 3,
            NotchView::Camera => 4,
            NotchView::AiUsage => 5,
            NotchView::Notes => 6,
            _ => 0,
        };
        let lifted = frame.icons.iter().position(|icon| icon.lift > 0.01);
        for (index, icon) in (0..).zip(frame.icons) {
            if !icon.visible || lifted == Some(index as usize) {
                continue;
            }
            self.tile_painter()
                .draw_nav_tab(frame, (index, icon, active), (left, top));
        }
        if let Some(idx) = lifted
            && let Ok(index) = u32::try_from(idx)
        {
            let icon = frame.icons[idx];
            if icon.visible {
                let x = left + 25.0 + icon.offset;
                let y = top + 14.0 + frame.nav_y;
                self.draw_nav_tab_shadow(
                    index,
                    (x, y),
                    (icon.lift, frame.nav_alpha * 0.45 * icon.lift),
                );
                self.tile_painter()
                    .draw_nav_tab(frame, (index, icon, active), (left, top));
            }
        }
    }

    fn draw_nav_tab_shadow(&mut self, index: u32, (x, y): (f64, f64), (lift, alpha): (f64, f64)) {
        let clip = self.viewport.clip(x - 16.0, y - 16.0, (32.0, 32.0));
        let (width, height) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if width == 0 || height == 0 || alpha <= 0.001 {
            return;
        }
        let local = (
            x - f64::from(clip.left) / self.viewport.scale,
            y - f64::from(clip.top) / self.viewport.scale,
        );
        let mut layer = self.scratch.take_patch((width, height));
        let source = if index == 0 { 1.0 } else { 0.45 };
        TilePainter::new(
            self.viewport.for_patch(&layer),
            self.glass,
            &mut layer,
            &mut self.scratch.sample_columns,
        )
        .tile(
            Tile::icon(nav_icon(index)).transform(1.0 + 0.14 * lift, 0.0),
            local,
            alpha / source,
        );
        self.blur_tab_shadow(&mut layer, lift);
        composite_over(self.surface, &layer, (clip.left, clip.top), self.glass);
        self.scratch.patch_scratch = layer;
    }

    fn blur_tab_shadow(&mut self, layer: &mut RgbaImage, lift: f64) {
        for px in layer.as_mut().as_chunks_mut::<4>().0 {
            *px = [0, 0, 0, px[0].max(px[1]).max(px[2]).max(px[3])];
        }
        let mut radii = [0; 3];
        if vnotch_core::glass::gaussian_box_radii(
            (6.0 * lift * self.viewport.scale) / 3.0,
            3,
            &mut radii,
        )
        .is_ok()
            && radii.iter().any(|&r| r > 0)
        {
            blur_rgba_layer(layer, &mut self.scratch.blur_scratch, radii);
        }
    }

    fn draw_update(
        &mut self,
        center: (f64, f64),
        pose: crate::control_center::UpdatePose,
    ) -> crate::Result<()> {
        let clip = self
            .viewport
            .clip(center.0 - 12.0, center.1 - 12.0, (24.0, 24.0));
        let shape = update_icon_shape()?;
        let mut target = Target {
            image: self.surface,
            clip,
            origin: (0.0, 0.0),
            opacity: pose.alpha,
            scale: self.viewport.scale,
        };
        crate::settings_view::paint_update_notification(&mut target, shape, center, pose.scale);
        Ok(())
    }

    pub(super) fn status(&mut self, frame: &Frame, top: f64, right: f64) -> crate::Result<()> {
        if let Some(pose) = frame.update {
            self.draw_update(
                (
                    right - frame.width + pose.x + pose.offset.0,
                    top + pose.y + pose.offset.1,
                ),
                pose,
            )?;
        }
        if !frame.widget || frame.page == NotchView::Secondary {
            return Ok(());
        }
        let (opacity, dx, dy) = frame.status_transform();
        for (index, y, alpha) in frame.status_items() {
            let id = index as usize - 11;
            let Some(offset) = frame.battery.offset(self.controls, id) else {
                continue;
            };
            let mut center = (
                right - offset + dx + frame.controls.dx[id] + frame.controls.pull[id].0,
                top + 14.0 + y + dy + frame.controls.pull[id].1,
            );
            center.0 += f64::from(id == 1) * frame.battery.extra() / 2.0;
            let scale = (1.0 + frame.controls.scale_delta[id]) * (1.0 + frame.controls.press[id]);
            if id == 2
                && let Some(icon) = frame.network_icon
            {
                self.network_glyph((icon, scale), center, alpha * opacity)?;
            } else {
                self.tile_painter().tile(
                    Tile::icon(index).transform(scale, 0.0),
                    center,
                    alpha * opacity * FULL_BRIGHT_ICON,
                );
            }
            if id == 1 && frame.battery != crate::battery::Pose::default() {
                self.battery_glyph(frame.battery, center, (alpha * opacity, scale))?;
            }
        }
        Ok(())
    }

    pub(super) fn network_glyph(
        &mut self,
        (index, scale): (u32, f64),
        origin: (f64, f64),
        opacity: f64,
    ) -> crate::Result<()> {
        let clip = self
            .viewport
            .clip(origin.0 - 12.0, origin.1 - 12.0, (24.0, 24.0));
        let icons = network_header_icons()?;
        let font = self.fonts.media(self.dpi)?;
        let target = Target {
            image: self.surface,
            origin,
            opacity,
            scale: self.viewport.scale,
            clip,
        };
        crate::canvas::Canvas { target, font }.morph_icon(
            1.0,
            (icons, index),
            (0.0, 0.0),
            (scale, 0.0, crate::canvas::WHITE),
        );
        Ok(())
    }

    pub(super) fn battery_glyph(
        &mut self,
        pose: crate::battery::Pose,
        origin: (f64, f64),
        (opacity, scale): (f64, f64),
    ) -> crate::Result<()> {
        let clip = self.viewport.clip(
            origin.0 - pose.extra() - 18.0,
            origin.1 - 15.0,
            (pose.extra() + 36.0, 30.0),
        );
        let font = self.fonts.media(self.dpi)?;
        if self.battery.is_none() {
            *self.battery = Some(crate::battery_view::Glyphs::load()?);
        }
        if (scale - 1.0).abs() <= 1e-6 {
            if let Some(glyphs) = self.battery.as_ref() {
                let target = Target {
                    image: self.surface,
                    origin,
                    scale: self.viewport.scale,
                    clip,
                    opacity,
                };
                glyphs.draw(target, font, pose)?;
            }
            return Ok(());
        }
        self.draw_scaled_battery(pose, (clip, origin), (opacity, scale))
    }

    fn draw_battery_into(
        &mut self,
        layer: &mut RgbaImage,
        (local, opacity): ((f64, f64), f64),
        pose: crate::battery::Pose,
    ) -> crate::Result<bool> {
        let Some((glyphs, font)) = self.battery.as_ref().zip(self.fonts.media.as_mut()) else {
            return Ok(false);
        };
        let clip = Clip {
            left: 0,
            top: 0,
            right: layer.width(),
            bottom: layer.height(),
        };
        let sub = Target {
            image: layer,
            origin: local,
            scale: self.viewport.scale,
            clip,
            opacity,
        };
        glyphs.draw(sub, font, pose).map(|()| true)
    }

    fn draw_scaled_battery(
        &mut self,
        pose: crate::battery::Pose,
        (clip, origin): (Clip, (f64, f64)),
        (opacity, scale): (f64, f64),
    ) -> crate::Result<()> {
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if w == 0 || h == 0 {
            return Ok(());
        }
        let mut layer = self.scratch.take_patch((w, h));
        let local = (
            origin.0 - f64::from(clip.left) / self.viewport.scale,
            origin.1 - f64::from(clip.top) / self.viewport.scale,
        );
        let res = self.draw_battery_into(&mut layer, (local, opacity), pose);
        if let Ok(true) = res {
            let pivot = (local.0 * self.viewport.scale, local.1 * self.viewport.scale);
            composite_scaled_patch(self.surface, &layer, (clip.left, clip.top), (pivot, scale));
        }
        self.scratch.patch_scratch = layer;
        res.map(|_| ())
    }

    pub(super) fn draw_charge_battery(
        &mut self,
        badge: crate::charging_view::BatteryPlacement,
        (min_x, max_x): (f64, f64),
        opacity: f64,
    ) -> crate::Result<()> {
        self.tile_painter().tile(
            Tile::icon(12)
                .transform(badge.scale, 0.0)
                .clipped_x(min_x, max_x),
            badge.center,
            opacity * FULL_BRIGHT_ICON,
        );
        self.battery_glyph(badge.pose, badge.center, (opacity, badge.scale))
    }

    pub(super) fn settings(&mut self, frame: &Frame, top: f64, (right, tray_width): (f64, f64)) {
        let tray = frame.page == NotchView::Secondary;
        let usage = frame.page == NotchView::AiUsage;
        let Some(base_offset) = frame.battery.offset(self.controls, 4) else {
            return;
        };
        let offset = if frame.widget {
            base_offset - frame.controls.dx[4]
        } else {
            27.0
        };
        let x = if usage {
            right - offset - 1.0 + frame.usage_x
        } else if tray {
            f64::from(WIDTH) / 2.0 + frame.tray_x + tray_width / 2.0 - 42.0
        } else {
            right - offset
        };
        let scale = frame.settings_scale
            * (1.0 + frame.controls.scale_delta[4])
            * (1.0 + frame.controls.press[4]);
        let angle = (frame.settings_angle + frame.controls.settings_spin - 45.0).to_radians();
        let page_alpha = if tray {
            frame.tray_alpha
        } else if usage {
            frame.usage_alpha
        } else {
            1.0 - frame.tray_alpha
        };
        self.tile_painter().tile(
            Tile::icon(6).transform(scale, angle),
            (
                x + frame.controls.pull[4].0,
                top + if usage { 15.0 } else { 14.0 } + frame.settings_y + frame.controls.pull[4].1,
            ),
            frame.settings_alpha * FULL_BRIGHT_ICON * page_alpha,
        );
    }
}
