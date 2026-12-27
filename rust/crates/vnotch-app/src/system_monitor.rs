//! Sample CPU, memory and non-loopback throughput while the System Monitor is visible.
use crate::Result;
use crate::canvas::{Canvas, WHITE};
use crate::clock::ClockCanvas;
use crate::motion::{Curve, ValueTween};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::time::Duration;
use vnotch_core::perf::sysmon::SystemMonitorState;
use vnotch_rust::sys::m03::perf::{sysmon_read_memory, sysmon_sample_cpu, sysmon_sample_network};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throughput_matches_system_monitor_presenter() {
        assert_eq!(rate(-1.0), "0 B/s");
        assert_eq!(rate(1023.0), "1023 B/s");
        assert_eq!(rate(1536.0), "1.5 KB/s");
        assert_eq!(rate(1_048_576.0), "1.0 MB/s");
    }

    #[test]
    fn worker_delivers_live_memory_and_cpu() {
        let worker = Worker::start().unwrap();
        let reading = worker.results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(reading.memory.ends_with(" GB"));
        assert!((0.0..=100.0).contains(&reading.cpu));
        assert!((0.0..=100.0).contains(&reading.ram));
    }

    #[test]
    fn bar_tween_interpolates_over_550ms_and_settles_to_idle() {
        let mut reading = Reading::default();
        let next = Reading {
            cpu: 80.0,
            ram: 60.0,
            ..Reading::default()
        };
        reading.apply_sample(next, 100.0, false);
        assert!(reading.animating(300.0));
        let (cpu, ram) = reading.bar_values(300.0);
        assert!(cpu > 20.0 && cpu < 80.0);
        assert!(ram > 15.0 && ram < 60.0);
        assert!(!reading.animating(650.0));
        let (cpu_end, ram_end) = reading.bar_values(650.0);
        assert!((cpu_end - 80.0).abs() < 1e-9 && (ram_end - 60.0).abs() < 1e-9);
    }

    #[test]
    fn small_changes_snap_independently_and_reduced_finishes_the_live_sample() {
        let mut reading = Reading::default();
        let sample = || Reading {
            cpu: 0.3,
            ram: 75.0,
            ..Reading::default()
        };
        reading.apply_sample(sample(), 0.0, false);
        let (cpu, ram) = reading.bar_values(100.0);
        assert_eq!(cpu, 0.3);
        assert!(ram > 0.0 && ram < 75.0);
        reading.apply_sample(sample(), 100.0, true);
        assert_eq!(reading.bar_values(100.0), (0.3, 75.0));
        assert!(!reading.animating(100.0));
    }

    #[test]
    fn default_network_displays_zero_throughput_fallback() -> Result<()> {
        let mut font = crate::text::Font::new(96)?;
        let mut image = image::RgbaImage::from_pixel(160, 120, image::Rgba([0, 0, 0, 255]));
        let mut canvas = Canvas {
            target: crate::canvas::Target {
                clip: crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 160,
                    bottom: 120,
                },
                image: &mut image,
                origin: (10.0, 60.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };
        Reading::default().draw(&mut canvas, "blue", (0.0, 0.0))?;
        let img = &image;
        let lit = (24..140)
            .flat_map(|x| (90..112).map(move |y| img.get_pixel(x, y)[0]))
            .filter(|&v| v > 100)
            .count();
        assert!(lit > 40);
        Ok(())
    }
}

#[derive(Default)]
pub struct Reading {
    cpu: f64,
    ram: f64,
    cpu_tween: ValueTween,
    ram_tween: ValueTween,
    sampled: bool,
    memory: String,
    down: String,
    up: String,
}

fn rate(bytes: f64) -> String {
    let value = bytes.max(0.0);
    if value >= 1_048_576.0 {
        format!("{:.1} MB/s", value / 1_048_576.0)
    } else if value >= 1024.0 {
        format!("{:.1} KB/s", value / 1024.0)
    } else {
        format!("{value:.0} B/s")
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Physical byte counts are displayed in GiB to one decimal place"
)]
fn sample(state: &mut SystemMonitorState, installed: &mut u64) -> Reading {
    let mut reading = Reading {
        cpu: sysmon_sample_cpu(state),
        ..Reading::default()
    };
    match sysmon_read_memory(*installed == 0) {
        Ok(m) => {
            if *installed == 0 {
                *installed = m.installed_physical.max(m.total_physical);
            }
            let used = m.total_physical.saturating_sub(m.available_physical);
            reading.ram = f64::from(m.memory_load_percent);
            let gib = 1_073_741_824.0;
            reading.memory = format!(
                "{:.1} / {:.1} GB",
                used as f64 / gib,
                *installed as f64 / gib
            );
        }
        Err(err) => crate::media::report(format_args!("RAM sample: {err}")),
    }
    match sysmon_sample_network(state) {
        Ok((down, up)) => {
            reading.down = rate(down);
            reading.up = rate(up);
        }
        Err(err) => crate::media::report(format_args!("Throughput sample: {err}")),
    }
    reading
}

pub struct Worker {
    _lifetime: Sender<()>,
    results: Receiver<Reading>,
}

impl Worker {
    pub fn start() -> Result<Self> {
        let (lifetime, stop) = bounded(0);
        let (send, results) = bounded(1);
        std::thread::Builder::new()
            .name("MainView system monitor".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut state = SystemMonitorState::default();
                let mut installed = 0;
                let mut delay = Duration::from_millis(250);
                loop {
                    if send.send(sample(&mut state, &mut installed)).is_err() {
                        break;
                    }
                    // Dropping the UI receiver or the lifetime sender interrupts the worker.
                    if !matches!(stop.recv_timeout(delay), Err(RecvTimeoutError::Timeout)) {
                        break;
                    }
                    delay = Duration::from_secs(1);
                }
            })?;
        Ok(Self {
            _lifetime: lifetime,
            results,
        })
    }

    pub fn receive(&self) -> Option<Reading> {
        self.results.try_recv().ok()
    }
}

const TRACK_WIDTH: f64 = 130.0;

fn update_bar(tween: &mut ValueTween, percent: f64, now: f64, reduced: bool) {
    if !percent.is_finite() {
        return;
    }
    let target = percent.clamp(0.0, 100.0);
    if reduced || (target - tween.value(now)).abs() * TRACK_WIDTH / 100.0 < 0.5 {
        *tween = ValueTween::snap(target, Curve::CubicOut);
    } else {
        tween.set(target, now, 550.0);
    }
}

impl Reading {
    pub fn apply_sample(&mut self, next: Self, now: f64, reduced: bool) {
        if !self.sampled {
            self.cpu_tween = ValueTween::snap(self.cpu.clamp(0.0, 100.0), Curve::CubicOut);
            self.ram_tween = ValueTween::snap(self.ram.clamp(0.0, 100.0), Curve::CubicOut);
            self.sampled = true;
        }
        update_bar(&mut self.cpu_tween, next.cpu, now, reduced);
        update_bar(&mut self.ram_tween, next.ram, now, reduced);
        self.cpu = next.cpu;
        self.ram = next.ram;
        self.memory = next.memory;
        self.down = next.down;
        self.up = next.up;
    }

    pub fn bar_values(&self, now: f64) -> (f64, f64) {
        if self.sampled {
            (self.cpu_tween.value(now), self.ram_tween.value(now))
        } else {
            (self.cpu.clamp(0.0, 100.0), self.ram.clamp(0.0, 100.0))
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        self.sampled && (self.cpu_tween.animating(now) || self.ram_tween.animating(now))
    }

    pub fn draw(&self, canvas: &mut Canvas<'_>, accent: &str, bars: (f64, f64)) -> Result<()> {
        use crate::settings_editor::SWATCHES;
        let ink = SWATCHES
            .iter()
            .find(|s| s.0 == accent)
            .unwrap_or(&SWATCHES[0])
            .2;
        let cpu = format!("{:.0}%", self.cpu);
        let ram = if self.memory.is_empty() {
            "—"
        } else {
            &self.memory
        };
        for (name, label, value, y) in [
            ("CPU", cpu.as_str(), bars.0, -37.0),
            ("RAM", ram, bars.1, 1.0),
        ] {
            canvas.left(name, (0.0, y, 34.0), (10.5, [179; 3]))?;
            let width = canvas.font.label(label, 13.0)?.advance / canvas.target.scale;
            canvas.left(label, ((130.0 - width).max(30.0), y, 100.0), (13.0, WHITE))?;
            canvas.fill([0.0, y + 13.0, TRACK_WIDTH, 5.0], 2.5, ink.map(|c| c / 6));
            canvas.fill(
                [
                    0.0,
                    y + 13.0,
                    TRACK_WIDTH * value.clamp(0.0, 100.0) / 100.0,
                    5.0,
                ],
                2.5,
                ink,
            );
        }
        self.network(canvas, ink)
    }

    fn network(&self, canvas: &mut Canvas<'_>, ink: [u8; 3]) -> Result<()> {
        for (x, down, raw) in [(0.0, true, &self.down), (65.0, false, &self.up)] {
            let value = if raw.is_empty() {
                "0 B/s"
            } else {
                raw.as_str()
            };
            let dy = if down { 1.0 } else { -1.0 };
            let mut arrow = ClockCanvas {
                image: canvas.target.image,
                clip: canvas.target.clip,
                center: (
                    (canvas.target.origin.0 + x + 4.75) * canvas.target.scale,
                    (canvas.target.origin.1 + 39.0) * canvas.target.scale,
                ),
                scale: canvas.target.scale,
                opacity: canvas.target.opacity,
            };
            arrow.stroke_over((0.0, -4.25), (0.0, 4.25), (1.5, ink));
            arrow.stroke_over((0.0, 4.25 * dy), (-3.8, 0.45 * dy), (1.5, ink));
            arrow.stroke_over((0.0, 4.25 * dy), (3.8, 0.45 * dy), (1.5, ink));
            canvas.left(value, (x + 14.0, 39.0, 51.0), (10.5, WHITE))?;
        }
        Ok(())
    }
}
