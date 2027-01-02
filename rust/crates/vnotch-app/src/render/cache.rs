use super::WIDTH;
use super::cover::BlurredCover;
use super::redraw::{Dial, StaticScene, TextStrip};
use super::shadow::{distance, ear_width};
use super::shell::ShellStyle;
use super::shell_rows::opaque_band;
use super::shell_rows::plain_shell_paired;
use super::spectrum::SpectrumRegion;
use super::viewport::Viewport;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;
use vnotch_core::platform::NotchView;

#[derive(PartialEq)]
pub(super) struct TrayShellKey {
    pub(super) width: u64,
    pub(super) height: u64,
    pub(super) radius: u64,
    pub(super) island_t: u64,
    pub(super) glow: u64,
    pub(super) dpi: u32,
    pub(super) enable_shadow: bool,
}

impl TrayShellKey {
    pub(super) fn new(
        (viewport, style): (Viewport, &ShellStyle),
        (glass, dpi): (bool, u32),
        (frame, tray): (&Frame, &crate::tray::Tray),
    ) -> Option<Self> {
        let settled_tray = !glass
            && style.active_fill == [0; 3]
            && style.border.is_none()
            && Self::eligible(frame, tray);
        settled_tray.then(|| Self {
            width: frame.width.to_bits(),
            height: frame.height.to_bits(),
            radius: frame.radius.to_bits(),
            island_t: viewport.island_t(frame).to_bits(),
            glow: frame.glow.to_bits(),
            dpi,
            enable_shadow: style.enable_shadow,
        })
    }

    fn eligible(frame: &Frame, tray: &crate::tray::Tray) -> bool {
        frame.page == NotchView::Secondary
            && frame.tray_alpha >= 1.0
            && frame.tray_x.abs() < 1e-6
            && !frame.morphing
            && frame.shell_bounce_delta.abs() < 1e-6
            && frame.bounce_axes().is_none()
            && frame.content_alpha <= 0.0
            && frame.timer_alpha <= 0.0
            && frame.notes_alpha <= 0.0
            && frame.mixer_alpha <= 0.0
            && frame.camera_alpha <= 0.0
            && frame.usage_alpha <= 0.0
            && frame.idle_alpha <= 0.0
            && frame.music.is_none()
            && frame.flying_cover.is_none()
            && frame.volume.is_none()
            && frame.device.is_none()
            && frame.notification.is_none()
            && frame.focus_ring.is_none()
            && frame.handoff.is_none()
            && frame.privacy.is_none()
            && frame.update.is_none()
            && frame.icons.iter().all(|icon| icon.lift <= 0.01)
            && tray.drop_feedback_pose().glow <= 0.001
    }
}

pub(super) struct TrayShellCache {
    pub(super) key: TrayShellKey,
    pub(super) clip: Clip,
    pub(super) columns: std::ops::Range<u32>,
    pub(super) edge_rows: Vec<u32>,
}

impl TrayShellCache {
    pub(super) fn capture(
        viewport: Viewport,
        frame: &Frame,
        top: f64,
        key: TrayShellKey,
    ) -> Option<Self> {
        let center = f64::from(WIDTH) * 0.5;
        let clip = viewport.clip(
            center - frame.width * 0.5 + 8.0,
            top,
            (frame.width - 16.0, frame.height - 8.0),
        );
        if !plain_shell_paired(
            viewport.width,
            &(clip.left..clip.right),
            viewport.scale,
            false,
        ) {
            return None;
        }
        let half = frame.width * 0.5 + 31.0;
        let columns = viewport.columns(center - half, center + half);
        let island_t = viewport.island_t(frame);
        let side =
            ((f64::from(clip.left) + 0.5) / viewport.scale - center).abs() - frame.width * 0.5;
        let mut edge_rows = Vec::new();
        for row in clip.top..clip.bottom {
            let y = (f64::from(row) + 0.5) / viewport.scale - top;
            let ear = ear_width(y) * (1.0 - island_t);
            if distance(side - ear, y, frame, island_t) > -0.5 / viewport.scale {
                edge_rows.push(row);
            }
        }
        Some(Self {
            key,
            clip,
            columns,
            edge_rows,
        })
    }

    pub(super) fn clear_region(&self, surface: &mut RgbaImage) {
        let clip = self.clip;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            let start = row as usize * stride;
            pixels[start + clip.left as usize..start + clip.right as usize].fill([0, 0, 0, 0]);
        }
        for &row in &self.edge_rows {
            let start = row as usize * stride;
            pixels[start + self.columns.start as usize..start + self.columns.end as usize]
                .fill([0, 0, 0, 0]);
        }
    }

    pub(super) fn finish_alpha(
        &self,
        surface: &mut RgbaImage,
        (frame, top): (&Frame, f64),
        scale: f64,
    ) {
        let clip = self.clip;
        let stride = surface.width() as usize;
        let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
        for row in clip.top..clip.bottom {
            if self.edge_rows.binary_search(&row).is_ok() {
                continue;
            }
            let start = row as usize * stride;
            let band = &mut pixels[start + clip.left as usize..start + clip.right as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            opaque_band(band, frame, scale, y);
        }
    }

    pub(super) fn damage(&self) -> Clip {
        if self.edge_rows.is_empty() {
            return self.clip;
        }
        Clip {
            left: self.clip.left.min(self.columns.start),
            right: self.clip.right.max(self.columns.end),
            top: self.clip.top,
            bottom: self.clip.bottom,
        }
    }
}

#[derive(Default)]
pub(super) struct RenderCache {
    pub(super) last_bounds: Option<Clip>,
    pub(super) greeting_text: Option<String>,
    copied_text: Option<String>,
    pub(super) dial: Dial,
    pub(super) text_strip: TextStrip,
    pub(super) spectrum: Option<SpectrumRegion>,
    pub(super) privacy_base: Option<(Frame, RgbaImage)>,
    pub(super) tray_shell: Option<TrayShellCache>,
    pub(super) previous: Option<StaticScene>,
    pub(super) blurred_covers: [Option<BlurredCover>; 2],
}

impl RenderCache {
    pub(super) fn begin_greeting(&mut self, surface: &mut RgbaImage) {
        self.previous = None;
        self.spectrum = None;
        self.privacy_base = None;
        self.tray_shell = None;
        self.clear_previous_shell(surface);
    }

    pub(super) fn configure(&mut self, liquid_glass: bool, (width, height): (u32, u32)) {
        self.previous = None;
        if liquid_glass
            || self
                .last_bounds
                .is_some_and(|old| old.right > width || old.bottom > height)
        {
            self.last_bounds = None;
        }
        self.invalidate_overlays();
    }

    pub(super) fn clear_previous_shell(&self, surface: &mut RgbaImage) {
        if let Some(old) = self.last_bounds {
            let stride = surface.width() as usize * 4;
            for row in surface
                .as_mut()
                .chunks_exact_mut(stride)
                .take(old.bottom as usize)
            {
                row[old.left as usize * 4..old.right as usize * 4].fill(0);
            }
        } else {
            surface.fill(0);
        }
    }

    pub(super) fn clear_localized_text(&mut self) {
        self.greeting_text = None;
        self.copied_text = None;
    }

    pub(super) fn copied_label_text(&mut self, locale: &vnotch_core::i18n::LocaleService) -> &str {
        self.copied_text
            .get_or_insert_with(|| {
                locale
                    .get("clipboard.copied")
                    .trim_start_matches(['✓', ' '])
                    .to_owned()
            })
            .as_str()
    }

    pub(super) fn trim_idle(&mut self) {
        if self.dial.raw.capacity() > 0 || self.dial.shaded.capacity() > 0 {
            self.dial = Dial::default();
        }
        if self.text_strip.raw.capacity() > 0 {
            self.text_strip = TextStrip::default();
        }
    }

    pub(super) fn invalidate_scene(&mut self) {
        self.previous = None;
        self.dial.raw.clear();
        self.dial.shaded.clear();
        self.text_strip.raw.clear();
    }

    pub(super) fn invalidate_overlays(&mut self) {
        self.privacy_base = None;
        self.tray_shell = None;
        self.spectrum = None;
    }
}
