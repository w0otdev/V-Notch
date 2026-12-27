//! `ChargingNotification` layout and battery glyph in MainWindow.xaml.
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
const ICON: f64 = 22.0;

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
        let panel = renderer.charge_panel.as_ref().unwrap();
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
        let panel = renderer.charge_panel.as_ref().unwrap();
        let dt = view.frame(1000.0).device.unwrap().roll_ms;
        assert!(panel.percent_flow.animating(dt));
        assert!(panel.rate_flow.animating(dt));
        assert!(!panel.rate_flow.animating(500.0));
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
    pub fn prepare_charge_panel(&mut self, charge: &Charge) -> Result<()> {
        let language = self.locale.current_culture();
        let rtl = vnotch_core::i18n::is_rtl_culture(&language);
        let decimal = crate::timer_view::locale_value(
            &crate::widgets::calendar_culture(&language),
            windows_sys::Win32::Globalization::LOCALE_SDECIMAL,
        )?;
        let mut charge = charge.clone();
        if let Some(watts) = &mut charge.watts {
            *watts = watts.replace('.', &decimal);
        }
        let status_text = self.locale.get(charge.key);
        self.charge_panel = Some(Panel::new(self.dpi, &status_text, charge, (decimal, rtl))?);
        Ok(())
    }

    pub fn show_charge(&mut self, view: &mut MainView, charge: Charge, now: f64) -> Result<bool> {
        if !view.accepts_device(CompactPillSlot::Charging, now) {
            return Ok(false);
        }
        self.prepare_charge_panel(&charge)?;
        let panel = self.charge_panel.as_mut().ok_or("Missing charging panel")?;
        if let Some(Content::Charging(old)) = view.device.as_ref().map(|notice| &notice.content)
            && !view.battery.is_reduced()
        {
            panel.percent_flow.sync(&old.percent, '.', (0.0, true));
            panel.percent_flow.sync(&charge.percent, '.', (0.0, false));
            if let (Some(from), Some(to)) = (&old.watts, &panel.charge.watts) {
                let from = from.replace('.', &panel.decimal);
                let separator = panel.decimal.chars().next().unwrap_or('.');
                panel.rate_flow.sync(&from, separator, (0.0, true));
                panel.rate_flow.sync(to, separator, (0.0, false));
            }
        }
        let width = (panel.status.width() + panel.fixed_width()).ceil() + 32.0;
        view.show_device(Content::Charging(charge), width, now)
    }
}

impl Panel {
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

    pub fn draw(&mut self, target: Target<'_>, width: f64, pose: Pose) -> Result<()> {
        let available = (width - self.fixed_width()).max(0.0);
        let (status, title_width) = self.status.fit(available)?;
        let ink = Self::accent(&self.charge);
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
        Self::battery(&mut canvas, (cx, y, pose), &self.charge, self.rtl);
        Ok(())
    }

    fn accent(charge: &Charge) -> Color {
        if charge.plugged {
            [48, 209, 88]
        } else {
            [255, 149, 0]
        }
    }

    fn battery(
        canvas: &mut Canvas<'_>,
        (cx, cy, pose): (f64, f64, Pose),
        charge: &Charge,
        rtl: bool,
    ) {
        let ink = Self::accent(charge);
        let fill = charge.fill;
        let sx = pose.sx * pose.icon_scale;
        let sy = pose.sy * pose.icon_scale;
        let rect = |x: f64, w: f64, h: f64| {
            let left = if rtl { -x - w } else { x };
            [cx + left * sx, cy - h * sy * 0.5, w * sx, h * sy]
        };
        let grey = [96; 3];
        let r = pose.icon_scale;
        canvas.fill(rect(-11.0, 20.0, 10.0), 2.5 * r, grey);
        canvas.fill(rect(-10.0, 18.0, 8.0), 1.5 * r, [0; 3]);
        canvas.fill(rect(9.5, 1.5, 5.0), r, grey);
        if fill > 0.0 {
            canvas.fill(rect(-9.5, 17.0 * fill, 7.0), 1.5 * fill * r, ink);
        }
    }
}
