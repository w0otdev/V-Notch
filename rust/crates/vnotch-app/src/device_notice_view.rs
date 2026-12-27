//! Compact Bluetooth connection and disconnection rows in MainWindow.xaml.
use crate::Result;
use crate::canvas::{Canvas, Target, WHITE};
use crate::device_notice::{Connection, Pose};
use crate::motion::MainView;
use crate::render::Renderer;
use crate::text::{Font, Weight};
use image::GrayImage;

const SIZE: f32 = 11.0;
const PREFIX: f64 = 30.0;
const GAP: f64 = 5.0;
const MARGIN: f64 = 20.0;

impl crate::device_notice::Content {
    pub fn inset(&self, island: bool) -> f64 {
        match (island, self) {
            (false, _) => 3.0,
            (true, Self::Charging(_)) => 1.0,
            (true, Self::Bluetooth(_)) => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsis_uses_the_original_cluster_advances_before_clipping() -> Result<()> {
        let mut font = Font::animated(120, Weight::Semibold)?;
        let name = "Bluetooth Wireless Mechanical Keyboard";
        let line = Line::new(&mut font, name)?;
        let mut prev_len = 0;
        let mut prev_width = 0.0;
        for max in [148.289, 169.316, 179.0] {
            let (text, actual) = line.fit(max)?;
            assert!(text.ends_with('…') && actual <= max, "{text}: {actual}");
            assert!(text.len() > prev_len && actual > prev_width);
            let stem = text.trim_end_matches('…');
            let stem_units = stem.encode_utf16().count();
            let next_non_ws = line.clusters.iter().find(|&&(end, _)| {
                end > stem_units
                    && !char::from_u32(u32::from(line.units[end - 1]))
                        .is_some_and(char::is_whitespace)
            });
            assert!(next_non_ws.is_some_and(|&(_, w)| w + line.ellipsis > max));
            prev_len = text.len();
            prev_width = actual;
        }
        Ok(())
    }

    #[test]
    fn device_panel_refreshes_localized_status_and_rtl_when_culture_changes() -> Result<()> {
        let mut renderer = Renderer::new(96, false)?;
        let device = Connection {
            name: "Studio Headphones".into(),
            icon: 1,
            connected: true,
        };
        renderer.locale.set_language("en");
        renderer.prepare_device_panel(&device)?;
        let en_panel = renderer.device_panel.as_ref().unwrap();
        assert!(!en_panel.rtl);
        assert_eq!(en_panel.culture, "en-US");
        let en_status = en_panel.status_line.units.clone();
        renderer.locale.set_language("ar");
        renderer.prepare_device_panel(&device)?;
        let ar_panel = renderer.device_panel.as_ref().unwrap();
        assert!(ar_panel.rtl);
        assert_eq!(ar_panel.culture, "ar-SA");
        assert_ne!(ar_panel.status_line.units, en_status);
        Ok(())
    }
}

pub(super) struct Line {
    units: Vec<u16>,
    clusters: Vec<(usize, f64)>,
    ellipsis: f64,
}

impl Line {
    fn new(font: &mut Font, value: &str) -> Result<Self> {
        Self::sized(font, value, SIZE)
    }

    pub(super) fn sized(font: &mut Font, value: &str, size: f32) -> Result<Self> {
        let clusters = font.clusters(value, size)?;
        let ellipsis = font.clusters("…", size)?.last().map_or(0.0, |c| c.1);
        Ok(Self {
            units: value.encode_utf16().collect(),
            clusters,
            ellipsis,
        })
    }

    pub(super) fn width(&self) -> f64 {
        self.clusters.last().map_or(0.0, |c| c.1)
    }

    pub(super) fn fit(&self, available: f64) -> Result<(String, f64)> {
        if self.width() <= available {
            return Ok((String::from_utf16(&self.units)?, self.width()));
        }
        if available < self.ellipsis {
            return Ok((String::new(), 0.0));
        }
        let count = self
            .clusters
            .partition_point(|(_, width)| width + self.ellipsis <= available);
        let (end, width) = self.clusters[..count]
            .iter()
            .rev()
            .copied()
            .find(|&(end, _)| {
                end > 0
                    && !char::from_u32(u32::from(self.units[end - 1]))
                        .is_some_and(char::is_whitespace)
            })
            .unwrap_or_default();
        let mut prefix = String::from_utf16(&self.units[..end])?;
        prefix.push('…');
        Ok((prefix, width + self.ellipsis))
    }
}

pub struct Panel {
    name: Font,
    status: Font,
    name_line: Line,
    status_line: Line,
    connected: bool,
    rtl: bool,
    culture: String,
}

impl Panel {
    fn matches(&self, device: &Connection, culture: &str) -> bool {
        self.connected == device.connected
            && self.culture == culture
            && self
                .name_line
                .units
                .iter()
                .copied()
                .eq(device.name.encode_utf16())
    }
}

impl Renderer {
    pub fn prepare_device_panel(&mut self, device: &Connection) -> Result<()> {
        let culture = self.locale.current_culture();
        if self
            .device_panel
            .as_ref()
            .is_some_and(|panel| panel.matches(device, &culture))
        {
            return Ok(());
        }
        let mut name = Font::animated(self.dpi, Weight::Semibold)?;
        let mut status = Font::animated(self.dpi, Weight::Regular)?;
        let rtl = vnotch_core::i18n::is_rtl_culture(&culture);
        name.set_rtl(rtl);
        status.set_rtl(rtl);
        let key = if device.connected {
            "bluetooth.connected"
        } else {
            "bluetooth.disconnected"
        };
        self.device_panel = Some(Panel {
            name_line: Line::new(&mut name, &device.name)?,
            status_line: Line::new(&mut status, &self.locale.get(key))?,
            name,
            status,
            rtl,
            culture,
            connected: device.connected,
        });
        Ok(())
    }

    pub fn show_device(
        &mut self,
        view: &mut MainView,
        connection: Connection,
        now: f64,
    ) -> Result<bool> {
        if !view.accepts_device(vnotch_core::platform::CompactPillSlot::Bluetooth, now) {
            return Ok(false);
        }
        self.prepare_device_panel(&connection)?;
        let panel = self
            .device_panel
            .as_ref()
            .ok_or("Missing Bluetooth panel")?;
        let width = panel.name_line.width() + panel.status_line.width();
        let desired = (width + PREFIX + GAP + MARGIN).ceil() + 28.0;
        view.show_device(connection, desired, now)
    }
}

impl Panel {
    pub fn draw(
        &mut self,
        target: Target<'_>,
        (width, pose): (f64, Pose),
        device: &Connection,
    ) -> Result<()> {
        let mut canvas = Canvas {
            target,
            font: &mut self.name,
        };
        let available = (width - MARGIN - PREFIX - GAP).max(0.0);
        let (status, status_width) = self.status_line.fit(available)?;
        let (name, name_width) = self.name_line.fit(available - status_width)?;
        let content = PREFIX + name_width + GAP + status_width;
        let x = |start: f64, span: f64| {
            if self.rtl {
                (content * 0.5 - start - span) * pose.sx
            } else {
                (start - content * 0.5) * pose.sx
            }
        };
        let y = pose.y * pose.sy;
        let center = (x(7.0, 0.0), y + 0.5 * pose.sy);
        let icons = crate::bluetooth_view::bluetooth_icons(false)?;
        Self::draw_icon(icons, &mut canvas, device, (pose, center));
        Self::dot(&mut canvas, device.connected, pose, (x(20.0, 5.0), y));
        let baseline = y + pose.sy;
        Self::text(
            &mut canvas,
            &name,
            (x(PREFIX, name_width), baseline, pose),
            (SIZE, WHITE),
        )?;
        let status_x = x(PREFIX + name_width + GAP, status_width);
        Self::text(
            &mut canvas.with_font(&mut self.status),
            &status,
            (status_x, baseline, pose),
            (SIZE, [176; 3]),
        )
    }

    fn dot(canvas: &mut Canvas<'_>, connected: bool, pose: Pose, (x, y): (f64, f64)) {
        let (dy, ink) = if connected {
            (0.5, [48, 209, 88])
        } else {
            (2.0, [255, 69, 58])
        };
        canvas.fill(
            [x, y + (dy - 2.5) * pose.sy, 5.0 * pose.sx, 5.0 * pose.sy],
            2.5,
            ink,
        );
    }

    pub(super) fn text(
        canvas: &mut Canvas<'_>,
        text: &str,
        (left, y, pose): (f64, f64, Pose),
        (size, ink): (f32, [u8; 3]),
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let scale = canvas.target.scale;
        let start = (canvas.target.origin.0 + left) * scale;
        let frac = start - start.floor();
        let label = canvas
            .font
            .projected(text, size, (frac, pose.sx, pose.sy))?;
        let center = (start.floor() + label.advance * 0.5) / scale - canvas.target.origin.0;
        canvas.target.draw_label(&label, (center, y), ink)
    }

    fn draw_icon(
        icons: &GrayImage,
        canvas: &mut Canvas<'_>,
        device: &Connection,
        (pose, center): (Pose, (f64, f64)),
    ) {
        // The popup atlas fits paths to 17 DIP. The compact template scales
        // each path inside its original 24 DIP viewbox to 14 DIP.
        let icon = device.icon.min(6);
        let size = [20.0, 18.0, 18.0, 20.0, 22.0, 20.0, 22.0][icon as usize];
        let ratio = 14.0 * size / (24.0 * 17.0);
        let dy = if device.icon == 1 {
            -2.0 * 14.0 / 24.0
        } else {
            0.0
        };
        canvas.icon(
            (icons, 7 + icon),
            (center.0, center.1 + dy * pose.icon_scale),
            (ratio * pose.icon_scale, 0.0, [10, 132, 255]),
        );
    }
}
