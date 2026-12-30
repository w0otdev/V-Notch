use crate::Result;
use crate::battery::Charge;
use crate::canvas::{Canvas, Color, Target, WHITE};
use crate::device_notice::{Content, Pose};
use crate::device_notice_view::{Line, Panel as DevicePanel};
use crate::motion::MainView;
use crate::render::Renderer;
use crate::text::{Font, Weight};
use crate::widgets::NumberFlow;
use vnotch_core::platform::CompactPillSlot;

const SIZE: f32 = 11.5;
const RATE_SIZE: f32 = 10.5;
const LEADING: f64 = 14.0;
const TRAILING: f64 = 10.0;
const ICON: f64 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BatteryPlacement {
    pub center: (f64, f64),
    pub scale: f64,
    pub pose: crate::battery::Pose,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watt_label_uses_the_selected_culture_without_changing_the_reading() -> Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        renderer.locale.set_language("vi");
        let charge = Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            has_power_rate: true,
            power_watts: 6.5,
            ..Default::default()
        });
        renderer.prepare_charge_panel(&charge)?;
        let panel = renderer.notices.charge().unwrap();
        assert_eq!(panel.charge.watts.as_deref(), Some("6,5 W"));
        assert_eq!(charge.watts.as_deref(), Some("6.5 W"));
        Ok(())
    }

    #[test]
    fn live_charge_retargets_both_number_flows_on_the_frame_clock() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            widget: false,
            island: false,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let mut charge = Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            percentage: 99,
            has_power_rate: true,
            power_watts: 9.5,
            ..Default::default()
        });
        renderer.show_charge(&mut view, charge.clone(), 0.0)?;
        charge.percent = "100%".into();
        charge.watts = Some("12 W".into());
        renderer.show_charge(&mut view, charge, 850.0)?;
        let panel = renderer.notices.charge().unwrap();
        let dt = view.frame(1000.0).device.unwrap().roll_ms;
        assert!(panel.percent_flow.animating(dt));
        assert!(panel.rate_flow.animating(dt));
        assert!(!panel.rate_flow.animating(500.0));
        Ok(())
    }

    #[test]
    fn draw_returns_in_notch_battery_placement_and_state() -> Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let charge = Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            percentage: 92,
            is_charging: true,
            is_plugged_in: true,
            has_power_rate: true,
            power_watts: 19.0,
            ..Default::default()
        });
        renderer.prepare_charge_panel(&charge)?;
        let panel = renderer.notices.charge().unwrap();
        let mut image = image::RgbaImage::new(360, 48);
        let pose = Pose {
            alpha: 1.0,
            y: 0.0,
            icon_scale: 1.0,
            sx: 1.08,
            sy: 1.0,
            roll_ms: 500.0,
        };
        let target = Target {
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 360,
                bottom: 48,
            },
            image: &mut image,
            origin: (180.0, 20.0),
            scale: 1.0,
            opacity: 1.0,
        };
        let badge = panel.draw(target, 300.0, pose)?;
        assert_eq!(
            badge.center,
            (180.0 + (150.0 - TRAILING - ICON / 2.0) * 1.08, 20.5)
        );
        assert_eq!(badge.scale, 1.0);
        assert_eq!(
            badge.pose,
            crate::battery::Pose {
                fill: 0.92,
                bolt: 1.0,
                mark: crate::battery::Mark::Empty,
                ..Default::default()
            }
        );
        Ok(())
    }
}

pub struct Panel {
    status: Line,
    title: Font,
    percent: Font,
    rate: Font,
    percent_width: f64,
    rate_width: f64,
    charge: Charge,
    percent_flow: NumberFlow,
    rate_flow: NumberFlow,
    decimal: String,
    rtl: bool,
}

fn charge_fonts(dpi: u32, rtl: bool) -> Result<(Font, Font, Font)> {
    let mut title = Font::animated(dpi, Weight::Semibold)?;
    let mut percent = Font::animated(dpi, Weight::Bold)?;
    let mut rate = Font::animated(dpi, Weight::Medium)?;
    for font in [&mut title, &mut percent, &mut rate] {
        font.set_rtl(rtl);
    }
    Ok((title, percent, rate))
}

impl Renderer {
    #[cfg(test)]
    pub fn prepare_charge_panel(&mut self, charge: &Charge) -> Result<()> {
        self.notices
            .prepare_charge(self.dpi, &self.locale, charge)?;
        Ok(())
    }

    pub fn show_charge(&mut self, view: &mut MainView, charge: Charge, now: f64) -> Result<bool> {
        if !view.accepts_device(CompactPillSlot::Charging, now) {
            return Ok(false);
        }
        let panel = self
            .notices
            .prepare_charge(self.dpi, &self.locale, &charge)?;
        if let Some(Content::Charging(old)) = view.device.as_ref().map(|notice| &notice.content)
            && !view.battery.is_reduced()
        {
            panel.transition_from(old, &charge);
        }
        let width = (panel.status.width() + panel.fixed_width()).ceil() + 32.0;
        view.show_device(Content::Charging(charge), width, now)
    }
}

impl Panel {
    pub(crate) fn localized(
        dpi: u32,
        locale: &vnotch_core::i18n::LocaleService,
        charge: &Charge,
    ) -> Result<Self> {
        let language = locale.current_culture();
        let rtl = vnotch_core::i18n::is_rtl_culture(&language);
        let decimal = crate::timer_view::locale_value(
            &crate::widgets::calendar_culture(&language),
            windows_sys::Win32::Globalization::LOCALE_SDECIMAL,
        )?;
        let mut charge = charge.clone();
        if let Some(watts) = &mut charge.watts {
            *watts = watts.replace('.', &decimal);
        }
        let status_text = locale.get(charge.key);
        Self::new(dpi, &status_text, charge, (decimal, rtl))
    }

    fn transition_from(&mut self, old: &Charge, charge: &Charge) {
        self.percent_flow.sync(&old.percent, '.', (0.0, true));
        self.percent_flow.sync(&charge.percent, '.', (0.0, false));
        if let (Some(from), Some(to)) = (&old.watts, &self.charge.watts) {
            let from = from.replace('.', &self.decimal);
            let separator = self.decimal.chars().next().unwrap_or('.');
            self.rate_flow.sync(&from, separator, (0.0, true));
            self.rate_flow.sync(to, separator, (0.0, false));
        }
    }

    fn new(dpi: u32, text: &str, charge: Charge, (decimal, rtl): (String, bool)) -> Result<Self> {
        let (mut title, mut percent, mut rate) = charge_fonts(dpi, rtl)?;
        let status = Line::sized(&mut title, text, SIZE)?;
        let percent_width = percent
            .clusters(&charge.percent, SIZE)?
            .last()
            .map_or(0.0, |c| c.1);
        let rate_width = match &charge.watts {
            Some(watts) => rate.clusters(watts, RATE_SIZE)?.last().map_or(0.0, |c| c.1) + 6.0,
            None => 0.0,
        };
        Ok(Self {
            status,
            title,
            percent,
            rate,
            percent_width,
            rate_width,
            charge,
            percent_flow: NumberFlow::default(),
            rate_flow: NumberFlow::default(),
            decimal,
            rtl,
        })
    }

    fn fixed_width(&self) -> f64 {
        LEADING + TRAILING + self.percent_width + 5.0 + self.rate_width + ICON
    }

    fn slot_x(&self, (offset, span, width): (f64, f64, f64), sx: f64) -> f64 {
        let x = LEADING + offset - width * 0.5;
        if self.rtl { (-x - span) * sx } else { x * sx }
    }

    fn slots(&self, available: f64, title_width: f64, (width, sx): (f64, f64)) -> [f64; 4] {
        let next = available + self.percent_width + 5.0;
        [
            self.slot_x((0.0, title_width, width), sx),
            self.slot_x((available, self.percent_width, width), sx),
            self.slot_x((next, self.rate_width - 6.0, width), sx),
            self.slot_x((next + self.rate_width + ICON / 2.0, 0.0, width), sx),
        ]
    }

    fn draw_flow_text(
        canvas: &mut Canvas<'_>,
        flow: &mut NumberFlow,
        (text, size, color): (&str, f32, Color),
        (x, y, pose): (f64, f64, Pose),
    ) -> Result<()> {
        if flow.animating(pose.roll_ms) {
            if (pose.sx - 1.0).abs() > 1e-4 || (pose.sy - 1.0).abs() > 1e-4 {
                let zoom = f64::midpoint(pose.sx, pose.sy);
                crate::menu_motion::with_scale(canvas, (x, y), zoom, |scaled| {
                    flow.draw(scaled, (x, y, size, color), (pose.roll_ms, 1))
                })?;
            } else {
                flow.draw(canvas, (x, y, size, color), (pose.roll_ms, 1))?;
            }
        } else {
            DevicePanel::text(canvas, text, (x, y, pose), (size, color))?;
        }
        Ok(())
    }

    pub(crate) fn draw(
        &mut self,
        target: Target<'_>,
        width: f64,
        pose: Pose,
    ) -> Result<BatteryPlacement> {
        let available = (width - self.fixed_width()).max(0.0);
        let (status, title_width) = self.status.fit(available)?;
        let ink = self.charge.accent();
        let origin = target.origin;
        let y = (pose.y + 1.0) * pose.sy;
        let [title_x, pct_x, rate_x, cx] = self.slots(available, title_width, (width, pose.sx));
        let mut canvas = Canvas {
            target,
            font: &mut self.title,
        };
        DevicePanel::text(&mut canvas, &status, (title_x, y, pose), (SIZE, WHITE))?;
        let mut percent = canvas.with_font(&mut self.percent);
        Self::draw_flow_text(
            &mut percent,
            &mut self.percent_flow,
            (&self.charge.percent, SIZE, ink),
            (pct_x, y, pose),
        )?;
        if let Some(watts) = &self.charge.watts {
            let mut label = canvas.with_font(&mut self.rate);
            Self::draw_flow_text(
                &mut label,
                &mut self.rate_flow,
                (watts, RATE_SIZE, [160; 3]),
                (rate_x, y, pose),
            )?;
        }
        Ok(BatteryPlacement {
            center: (origin.0 + cx, origin.1 + (pose.y + 0.5) * pose.sy),
            scale: pose.icon_scale,
            pose: self.charge.glyph_pose(),
        })
    }
}
