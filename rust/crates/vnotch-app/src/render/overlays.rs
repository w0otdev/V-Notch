use super::viewport::Viewport;
use super::{Renderer, WIDTH};
use crate::canvas::Target;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct ChargeBadge {
    pub(super) placement: crate::charging_view::BatteryPlacement,
    pub(super) bounds: (f64, f64),
    pub(super) alpha: f64,
}

#[derive(Default)]
pub(crate) struct NoticePanels {
    notice: Option<crate::notification_view::Panel>,
    quota: Option<crate::notification_view::QuotaPanel>,
    device_panel: Option<crate::device_notice_view::Panel>,
    charge_panel: Option<crate::charging_view::Panel>,
}

impl NoticePanels {
    pub(crate) fn prepare_device(
        &mut self,
        dpi: u32,
        locale: &vnotch_core::i18n::LocaleService,
        device: &crate::device_notice::Connection,
    ) -> crate::Result<&crate::device_notice_view::Panel> {
        let culture = locale.current_culture();
        if !self
            .device_panel
            .as_ref()
            .is_some_and(|panel| panel.matches(device, &culture))
        {
            self.device_panel = Some(crate::device_notice_view::Panel::new(
                dpi, locale, culture, device,
            )?);
        }
        self.device_panel
            .as_ref()
            .ok_or_else(|| "Missing Bluetooth panel".into())
    }

    pub(crate) fn prepare_charge(
        &mut self,
        dpi: u32,
        locale: &vnotch_core::i18n::LocaleService,
        charge: &crate::battery::Charge,
    ) -> crate::Result<&mut crate::charging_view::Panel> {
        let panel = crate::charging_view::Panel::localized(dpi, locale, charge)?;
        Ok(self.charge_panel.insert(panel))
    }

    #[cfg(test)]
    pub(crate) fn device(&mut self) -> Option<&mut crate::device_notice_view::Panel> {
        self.device_panel.as_mut()
    }

    #[cfg(test)]
    pub(crate) fn charge(&mut self) -> Option<&mut crate::charging_view::Panel> {
        self.charge_panel.as_mut()
    }

    pub(super) fn sync_device_panel(
        &mut self,
        dpi: u32,
        locale: &vnotch_core::i18n::LocaleService,
        device: Option<&crate::device_notice::Content>,
    ) -> crate::Result<()> {
        use crate::device_notice::Content;
        match device {
            Some(Content::Charging(charge)) => {
                self.device_panel = None;
                if self.charge_panel.is_none() {
                    self.prepare_charge(dpi, locale, charge)?;
                }
            }
            Some(Content::Bluetooth(connection)) => {
                self.charge_panel = None;
                if self.device_panel.is_none() {
                    self.prepare_device(dpi, locale, connection)?;
                }
            }
            None => {
                self.clear_device();
            }
        }
        Ok(())
    }

    pub(crate) fn show_notice(&mut self, panel: crate::notification_view::Panel) {
        self.notice = Some(panel);
        self.quota = None;
    }

    pub(crate) fn show_quota(&mut self, panel: crate::notification_view::QuotaPanel) {
        self.quota = Some(panel);
        self.notice = None;
    }

    pub(crate) fn has_quota(&self) -> bool {
        self.quota.is_some()
    }

    pub(crate) fn notice_mut(&mut self) -> Option<&mut crate::notification_view::Panel> {
        self.notice.as_mut()
    }

    #[cfg(test)]
    pub(crate) fn notice(&self) -> Option<&crate::notification_view::Panel> {
        self.notice.as_ref()
    }

    pub(crate) fn clear_banner(&mut self) {
        self.notice = None;
        self.quota = None;
    }

    pub(crate) fn clear_device(&mut self) {
        self.device_panel = None;
        self.charge_panel = None;
    }
}

pub(super) struct OverlayPass<'a> {
    panels: &'a mut NoticePanels,
    scratch: &'a mut super::scratch::RenderScratch,
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    dpi: u32,
    locale: &'a vnotch_core::i18n::LocaleService,
    volume: &'a mut Option<crate::volume_view::View>,
}

impl<'a> OverlayPass<'a> {
    pub(super) fn bind(renderer: &'a mut Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            panels: &mut renderer.notices,
            scratch: &mut renderer.scratch,
            surface: &mut renderer.surface,
            dpi: renderer.dpi,
            locale: &renderer.locale,
            volume: &mut renderer.volume,
        }
    }

    pub(super) fn notification(
        &mut self,
        frame: &Frame,
        top: f64,
        blur: bool,
    ) -> crate::Result<()> {
        let Some(pose) = frame.notification else {
            self.panels.clear_banner();
            return Ok(());
        };
        let center = f64::from(WIDTH) * 0.5;
        if self.panels.quota.is_some() {
            return self.draw_quota(frame, top, pose);
        }
        let Some(panel) = self.panels.notice.as_mut() else {
            return Ok(());
        };
        let (y, [left, clip_y, width, height]) =
            panel.placement((center, top), (frame.width, frame.height), pose);
        let clip = self.viewport.clip(left, clip_y, (width, height));
        let mut target = Target {
            image: self.surface,
            origin: (center, y),
            clip: self.viewport.clip(
                center - frame.width * 0.5 + pose.x,
                top + 12.0 + pose.y,
                (frame.width, (frame.height - 24.0).max(0.0)),
            ),
            scale: self.viewport.scale,
            opacity: 1.0,
        };
        crate::notification_view::draw_feedback(
            &mut target,
            pose,
            (panel.height - pose.shell.1) * 0.5,
        );
        let pivot = (center + pose.x, y + panel.height * 0.2 + pose.y);
        super::panels::draw_morphed_panel(target, self.scratch, (pivot, pose.scale), |target| {
            panel.draw(target, pose, blur)
        })?;
        crate::notification_view::banner_edges(
            self.surface,
            self.viewport.scale,
            clip,
            [left, clip_y, left + width, clip_y + height],
        );
        Ok(())
    }

    fn draw_quota(
        &mut self,
        frame: &Frame,
        top: f64,
        pose: crate::notification::Pose,
    ) -> crate::Result<()> {
        let center = f64::from(WIDTH) * 0.5;
        let clip = self
            .viewport
            .clip(center - frame.width / 2.0, top, (frame.width, frame.height));
        if let Some(panel) = self.panels.quota.as_mut() {
            let mut target = Target {
                image: self.surface,
                origin: (center, top),
                clip,
                scale: self.viewport.scale,
                opacity: 1.0,
            };
            crate::notification_view::draw_feedback(&mut target, pose, 0.0);
            let pivot = (center + pose.x, top + panel.pivot_y() + pose.y);
            return super::panels::draw_morphed_panel(
                target,
                self.scratch,
                (pivot, pose.scale),
                |target| panel.draw(target, pose),
            );
        }
        Ok(())
    }

    pub(super) fn draw_device(
        &mut self,
        frame: &Frame,
        top: f64,
        notice: Option<&crate::device_notice::Notice>,
    ) -> crate::Result<Option<ChargeBadge>> {
        let (Some(pose), Some(device)) = (frame.device.filter(|p| p.alpha > 0.0), notice) else {
            return Ok(None);
        };
        let left = (f64::from(WIDTH) - frame.width) / 2.0;
        let clip = self.viewport.clip(left, top, (frame.width, frame.height));
        let y = top + frame.height / 2.0 - device.content.inset(self.viewport.island) * pose.sy;
        let width = frame.width / pose.sx;
        let target = Target {
            image: self.surface,
            origin: (f64::from(WIDTH) / 2.0, y),
            clip,
            opacity: pose.alpha,
            scale: self.viewport.scale,
        };
        match (
            &device.content,
            self.panels.device_panel.as_mut(),
            self.panels.charge_panel.as_mut(),
        ) {
            (crate::device_notice::Content::Bluetooth(conn), Some(panel), _) => {
                panel.draw(target, (width, pose), conn)?;
                Ok(None)
            }
            (crate::device_notice::Content::Charging(_), _, Some(panel)) => {
                let badge = panel.draw(target, width, pose)?;
                Ok(Some(ChargeBadge {
                    placement: badge,
                    bounds: (left, left + frame.width),
                    alpha: pose.alpha,
                }))
            }
            _ => Err("Missing compact notification panel".into()),
        }
    }

    pub(super) fn draw_volume(
        &mut self,
        frame: &Frame,
        top: f64,
        artwork: &crate::artwork::Artwork,
    ) -> crate::Result<()> {
        if let Some(pose) = frame.volume.filter(|pose| pose.alpha > 0.0) {
            let left = (f64::from(WIDTH) - frame.width) * 0.5;
            let clip = self.viewport.clip(left, top, (frame.width, frame.height));
            if self.volume.is_none() {
                *self.volume = Some(crate::volume_view::View::new(self.dpi)?);
            }
            let target = Target {
                clip,
                image: self.surface,
                scale: self.viewport.scale,
                origin: (
                    left + frame.width * 0.5 + pose.offset.0,
                    top + frame.height * 0.5 + pose.offset.1,
                ),
                opacity: pose.alpha,
            };
            if let Some(panel) = self.volume.as_mut() {
                panel.draw(
                    target,
                    (&pose, frame.width),
                    (
                        artwork.tint(),
                        vnotch_core::i18n::is_rtl_culture(&self.locale.current_culture()),
                    ),
                )?;
            }
        }
        Ok(())
    }
}
