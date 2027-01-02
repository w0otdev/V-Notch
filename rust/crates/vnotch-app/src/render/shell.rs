use super::WIDTH;
use super::glass_rows::{GlassRowGeom, glass_shell_row};
use super::layers::{clear_outside, clear_outside_dirty, for_each_shell_row};
use super::shadow::{GlassShadow, ShadowRow};
use super::shell_rows::{ShellRow, plain_shell_paired};
use super::viewport::Viewport;
use crate::canvas::{Color, DARK_INK, WHITE};
use crate::clock::Clip;
use crate::glass::GlassAccess;
use crate::motion::Frame;
use image::RgbaImage;
use vnotch_core::platform::NotchView;

pub(super) fn paint_plain_base(surface: &mut RgbaImage, clip: Clip) {
    let stride = surface.width() as usize;
    let (pixels, _) = surface.as_mut().as_chunks_mut::<4>();
    for row in clip.top..clip.bottom {
        let start = row as usize * stride;
        pixels[start + clip.left as usize..start + clip.right as usize].fill([0, 0, 0, 255]);
    }
}

pub(super) struct ShellStyle {
    pub(super) glass_access: GlassAccess,
    pub(super) liquid_glass: bool,
    pub(super) glass_style: (f64, f64, f64),
    pub(super) fill: [u8; 3],
    pub(super) compact_ink: Color,
    pub(super) active_fill: [u8; 3],
    pub(super) border: Option<[u8; 3]>,
    pub(super) enable_shadow: bool,
}

impl Default for ShellStyle {
    fn default() -> Self {
        Self {
            glass_access: GlassAccess::system(),
            liquid_glass: false,
            glass_style: (3.0, 20.0, 0.0),
            fill: [0; 3],
            compact_ink: WHITE,
            active_fill: [0; 3],
            border: None,
            enable_shadow: true,
        }
    }
}

impl ShellStyle {
    pub(super) fn backdrop_access(&self) -> GlassAccess {
        if self.liquid_glass {
            self.glass_access.for_liquid_glass()
        } else {
            self.glass_access
        }
    }

    pub(super) fn glass_enabled(&self, plate: Option<&crate::glass::Plate>) -> bool {
        self.liquid_glass || plate.is_some()
    }

    pub(super) fn configure_glass(&mut self, data: &vnotch_core::settings::NotchSettings) {
        self.liquid_glass = data.notch_style.eq_ignore_ascii_case("liquidglass");
        self.glass_style = (
            data.liquid_glass.power_factor,
            f64::from(data.liquid_glass.shadow_spread.clamp(0, 60)),
            0.0,
        );
    }

    pub(super) fn configure_appearance(&mut self, data: &vnotch_core::settings::NotchSettings) {
        use crate::settings_editor::color;
        self.enable_shadow = data.enable_shadow;
        let appearance = data.notch_appearance();
        self.fill = color(&appearance.fill).unwrap_or_default();
        self.compact_ink = if appearance.dark_ink {
            vnotch_core::imaging::palette::ensure_contrast(DARK_INK, self.fill, 4.5)
        } else {
            WHITE
        };
        self.active_fill = color(&appearance.active_fill).unwrap_or_default();
        self.border = color(&appearance.border).filter(|_| data.enable_notch_border);
    }

    fn shell_fill(&self, page: NotchView) -> [u8; 3] {
        if page == NotchView::Compact {
            self.fill
        } else {
            self.active_fill
        }
    }
}

pub(super) struct ShellPainter<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    style: &'a ShellStyle,
    glass: Option<&'a crate::glass::Plate>,
    last_bounds: &'a mut Option<Clip>,
    dirty: &'a mut Clip,
}

impl<'a> ShellPainter<'a> {
    pub(super) fn draw_greeting(
        &mut self,
        frame: &Frame,
        startup: &crate::greeting::Startup,
        now: f64,
    ) {
        let top = self.viewport.shell_top(frame);
        self.paint_glass_backdrop(frame, top, Some((WHITE, 1.)));
        self.shell(frame, top);
        let center = f64::from(WIDTH) / 2.0;
        let clip = self
            .viewport
            .clip(center - frame.width / 2.0, top, (frame.width, frame.height));
        let mut canvas = crate::clock::ClockCanvas {
            image: self.surface,
            clip,
            center: (
                center * self.viewport.scale,
                (top + frame.height / 2.0) * self.viewport.scale,
            ),
            scale: self.viewport.scale,
            opacity: 1.0,
        };
        startup.paint(&mut canvas, frame.width, now);
    }

    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            style: &renderer.style,
            glass: renderer.glass.as_ref(),
            surface: &mut renderer.surface,
            last_bounds: &mut renderer.cache.last_bounds,
            dirty: &mut renderer.dirty,
        }
    }

    fn mark_damage(&mut self, columns: &std::ops::Range<u32>, bottom: u32) -> Clip {
        let bounds = Clip {
            left: columns.start,
            right: columns.end,
            top: 0,
            bottom,
        };
        match self.last_bounds.replace(bounds) {
            Some(old) => Clip {
                left: bounds.left.min(old.left),
                right: bounds.right.max(old.right),
                top: 0,
                bottom: bounds.bottom.max(old.bottom),
            },
            None => Clip {
                left: 0,
                right: self.viewport.width,
                top: 0,
                bottom: self.viewport.height,
            },
        }
    }

    pub(super) fn plain_shell_rows(
        &mut self,
        (frame, top): (&Frame, f64),
        columns: &std::ops::Range<u32>,
        rows: &[u32],
    ) {
        let scale = self.viewport.scale;
        let paired = plain_shell_paired(self.surface.width(), columns, scale, false);
        let (island_t, shadow_offset) = (self.viewport.island_t(frame), frame.shadow_offset(scale));
        let stride = self.surface.width() as usize;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for &row in rows {
            let offset = row as usize * stride;
            let line = &mut pixels[offset + columns.start as usize..offset + columns.end as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            let shadow = self
                .style
                .enable_shadow
                .then(|| ShadowRow::new(y + shadow_offset, frame, island_t));
            let style = ShellRow::new(frame, (y, scale), island_t, shadow);
            if paired {
                style.symmetric(line);
            } else {
                style.tinted(line, columns.start, ([0; 3], None));
            }
        }
    }

    pub(super) fn paint_glass_backdrop(
        &mut self,
        frame: &Frame,
        top: f64,
        ink: Option<(Color, f64)>,
    ) {
        if !self.style.glass_enabled(self.glass) {
            return;
        }
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let clip = self.viewport.clip(left, top, (frame.width, frame.height));
        match (self.style.backdrop_access(), self.glass) {
            (GlassAccess::Live, Some(plate)) => {
                if plate.composition_frame().is_some() {
                    let stride = self.surface.width() as usize;
                    let pixels = self.surface.as_mut().as_chunks_mut::<4>().0;
                    for row in clip.top..clip.bottom {
                        let start = row as usize * stride;
                        pixels[start + clip.left as usize..start + clip.right as usize].fill([0; 4]);
                    }
                } else {
                    plate.paint(self.surface, frame, (self.viewport.scale, top));
                    if ink.is_none() {
                        crate::glass::Plate::compress_highlights(self.surface, clip);
                    }
                }
                if let Some(text) = ink {
                    let glow = super::shadow::radial_glow(frame.glow, 0.);
                    plate.protect_text((self.surface, clip), text, glow);
                }
            }
            (GlassAccess::Contrast { fill, ink }, _) => {
                self.paint_contrast_base(frame, (clip, top), (fill, ink));
            }
            _ => paint_plain_base(self.surface, clip),
        }
    }

    fn paint_contrast_base(
        &mut self,
        frame: &Frame,
        (clip, top): (Clip, f64),
        (fill, ink): (Color, Color),
    ) {
        let scale = self.viewport.scale;
        let island = self.viewport.island_t(frame);
        let power = self.style.glass_style.0;
        let stride = self.surface.width() as usize;
        let pixels = self.surface.as_mut().as_chunks_mut::<4>().0;
        let border = [ink[0], ink[1], ink[2], 255];
        for_each_shell_row(pixels, stride, clip.top..clip.bottom, |row, line| {
            let y = (f64::from(row) + 0.5) / scale - top;
            let span = &mut line[clip.left as usize..clip.right as usize];
            if y.min(frame.height - y) < 1. {
                span.fill(border);
                return;
            }
            span.fill([fill[0], fill[1], fill[2], 255]);
            let edge = |column| {
                let x = (f64::from(column) + 0.5) / scale - f64::from(WIDTH) * 0.5;
                crate::glass::inside(frame, island, power, (x, y)) < 1.
            };
            let cols = clip.left..clip.right;
            let left = cols.clone().take_while(|&x| edge(x)).count();
            let right = cols.rev().take_while(|&x| edge(x)).count();
            let end = span.len() - right;
            span[..left].fill(border);
            span[end..].fill(border);
        });
    }

    pub(super) fn glass_shell(
        &mut self,
        frame: &Frame,
        top: f64,
        (power, spread, shadow): (f64, f64, f64),
    ) {
        let (scale, center) = (self.viewport.scale, f64::from(WIDTH) * 0.5);
        let extent = frame.width * 0.5 + spread + 2.0;
        let columns = self.viewport.columns(center - extent, center + extent);
        let rows = self.viewport.rows(0.0, top + frame.height + spread + 4.0);
        *self.dirty = self.mark_damage(&columns, rows.end);
        clear_outside(self.surface, &columns, rows.end);
        if self.glass.and_then(crate::glass::Plate::composition_frame).is_some() {
            return;
        }
        let island_t = self.viewport.island_t(frame);
        let profile = GlassShadow {
            frame,
            island_t,
            power,
            scale,
            strength: shadow,
            normalization: 20.0 / spread.max(1.0),
        };
        let surface_w = self.surface.width();
        let geom = GlassRowGeom::new(frame.width, (scale, center, surface_w), &columns);
        let use_shadow = self.style.enable_shadow && shadow > 0.0;
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for_each_shell_row(pixels, surface_w as usize, rows, |row, line| {
            let y = (f64::from(row) + 0.5) / scale - top;
            let shade =
                use_shadow.then(|| ShadowRow::glass(y, frame, island_t, profile.normalization));
            glass_shell_row(line, &profile, shade.as_ref(), (y, &geom));
        });
    }

    pub(super) fn shell(&mut self, frame: &Frame, top: f64) {
        if let Some(plate) = self.glass {
            self.glass_shell(frame, top, (plate.power, plate.spread, plate.shadow));
        } else if self.style.liquid_glass
            && matches!(self.style.glass_access, GlassAccess::Contrast { .. })
        {
            self.glass_shell(&Frame { glow: 0., ..*frame }, top, self.style.glass_style);
        } else if self.style.liquid_glass {
            self.glass_shell(frame, top, self.style.glass_style);
        } else {
            self.plain_shell(frame, top);
        }
    }

    fn plain_shell(&mut self, frame: &Frame, top: f64) {
        let scale = self.viewport.scale;
        let fill = self.style.shell_fill(frame.page);
        let center = f64::from(WIDTH) * 0.5;
        let customized = fill != [0; 3] || self.style.border.is_some();
        let shadow_sy = frame.bounce_axes().map_or(1.0, |(_, sy)| sy);
        let shadow_frame = Frame {
            height: frame.height / shadow_sy,
            ..*frame
        };
        let half = frame.width * 0.5 + 31.0;
        let columns = self.viewport.columns(center - half, center + half);
        let rows = self.viewport.rows(0.0, top + frame.height + 24.0);
        *self.dirty = self.mark_damage(&columns, rows.end);
        clear_outside_dirty(self.surface, *self.dirty, &columns, rows.end);
        let paired = plain_shell_paired(self.surface.width(), &columns, scale, customized);
        let (island_t, shadow_offset) = (self.viewport.island_t(frame), frame.shadow_offset(scale));
        let (stride, enable_shadow, border) = (
            self.surface.width() as usize,
            self.style.enable_shadow,
            self.style.border,
        );
        let (pixels, _) = self.surface.as_mut().as_chunks_mut::<4>();
        for_each_shell_row(pixels, stride, rows, |row, full_line| {
            let line = &mut full_line[columns.start as usize..columns.end as usize];
            let y = (f64::from(row) + 0.5) / scale - top;
            let shadow = enable_shadow
                .then(|| ShadowRow::new(y / shadow_sy + shadow_offset, &shadow_frame, island_t));
            let style = ShellRow::new(frame, (y, scale), island_t, shadow);
            if paired {
                style.symmetric(line);
            } else {
                style.tinted(line, columns.start, (fill, border));
            }
        });
    }
}
