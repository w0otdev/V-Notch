//! Masked preview from `ClipboardTray` and `DustParticleOverlay`, in DIPs.
use super::Result;
use super::canvas::{Canvas, Target, WHITE};
use super::motion::{progress, spline};
use super::text::Label;
use std::cell::Cell;
use vnotch_core::clipboard::{ClipboardKind, EntryId};
use vnotch_core::foundation::particles::{
    DustParticle, DustRasterSurface, DustRngState, DustStepInput, dust_particles_dissolve_impulse,
    dust_particles_init, dust_particles_rasterize_pbgra32, dust_particles_step,
};
use vnotch_core::imaging::blur::box_blur_alpha;
use zeroize::{Zeroize, Zeroizing};

const IDLE_INTERVAL: f64 = 1000.0 / 45.0;
const DISSOLVE: f64 = 360.0;
const REFORM: f64 = 240.0;
const FADE: f64 = 300.0;

enum Phase {
    Idle,
    Dissolving(f64),
    Hidden,
    StartReform,
    Reforming(f64),
}

pub struct Mask {
    pub requested: bool,
    pub size: (f64, f64),
    kind: ClipboardKind,
    preview_size: Cell<Option<(f64, f64)>>,
    text: Option<Zeroizing<String>>,
    phase: Phase,
    particles: Vec<DustParticle>,
    rng: DustRngState,
    last: f64,
    next: f64,
    fade: f64,
    reduced: bool,
}

fn estimated_size(bytes: i64, kind: ClipboardKind) -> (f64, f64) {
    match kind {
        ClipboardKind::Image => (210.0, 110.0),
        ClipboardKind::File => (182.0, 97.0),
        _ => {
            let count = f64::from(i32::try_from(bytes.clamp(6, 140)).unwrap_or(140));
            let lines = (count / 22.0).ceil().min(5.0);
            ((8.2 * count).min(182.0), lines * 19.0 + 4.0)
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "M01 uses f32 impulses and step times for bounded card coordinates"
)]
impl Mask {
    pub fn new(bytes: i64, kind: ClipboardKind, now: f64, reduced: bool) -> Result<Self> {
        let random = EntryId::new_random()?.0;
        let mut mask = Self {
            requested: false,
            size: estimated_size(bytes, kind),
            kind,
            preview_size: Cell::new(None),
            text: None,
            phase: Phase::Idle,
            particles: Vec::new(),
            rng: DustRngState {
                rng_state: u32::from_le_bytes(random[..4].try_into()?) | 1,
                r2_sequence: 0,
            },
            last: now,
            next: now + IDLE_INTERVAL,
            fade: 0.0,
            reduced,
        };
        mask.init(mask.size)?;
        Ok(mask)
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn reset_capture_seed(&mut self, seed: u32) -> Result<()> {
        self.rng = DustRngState {
            rng_state: seed,
            r2_sequence: 0,
        };
        self.init(self.size)
    }

    fn init(&mut self, size: (f64, f64)) -> Result<()> {
        self.particles.resize(180, DustParticle::default());
        let count = dust_particles_init(&mut self.particles, size.0, size.1, &mut self.rng)?;
        self.particles.truncate(count);
        Ok(())
    }

    pub fn animating(&self) -> bool {
        matches!(self.phase, Phase::StartReform)
            || (!self.reduced && !matches!(self.phase, Phase::Hidden))
    }

    pub fn active_transition(&self) -> bool {
        matches!(
            self.phase,
            Phase::Dissolving(_) | Phase::Reforming(_) | Phase::StartReform
        )
    }

    pub fn due(&self, now: f64) -> bool {
        self.animating() && (!matches!(self.phase, Phase::Idle) || now + 0.1 >= self.next)
    }

    pub fn revealed(&self) -> bool {
        self.text.is_some()
    }

    pub fn fade(&self) -> f64 {
        self.fade.clamp(0.0, 1.0)
    }

    pub fn reveal(&mut self, text: Zeroizing<String>, now: f64) {
        if !std::mem::take(&mut self.requested)
            || (self.kind != ClipboardKind::Image && text.is_empty())
        {
            return;
        }
        self.text = Some(text);
        if self.reduced {
            self.phase = Phase::Hidden;
            self.fade = 1.0;
            return;
        }
        self.phase = Phase::Dissolving(now);
        self.last = now;
        self.fade = 0.0;
        dust_particles_dissolve_impulse(
            &mut self.particles,
            self.size,
            (self.size.0 as f32 * 0.5, self.size.1 as f32 * 0.5),
            &mut self.rng.rng_state,
        );
        self.step(0.0, 1.0);
    }

    pub fn hide(&mut self) {
        self.text = None;
        self.fade = 0.0;
        self.phase = Phase::StartReform;
    }

    fn reform(&mut self, now: f64) -> Result<()> {
        // WPF first reforms in the current text bounds. A later size change
        // reseeds the particles in the masked host with the same RNG stream.
        if let Some(size) = self.preview_size.take()
            && size != self.size
        {
            self.init(size)?;
        }
        self.init(self.size)?;
        self.phase = if self.reduced {
            Phase::Idle
        } else {
            Phase::Reforming(now)
        };
        self.last = now;
        self.step(0.0, if self.reduced { 1.0 } else { 0.0 });
        Ok(())
    }

    pub fn advance(&mut self, now: f64, reduced: bool) -> Result<bool> {
        let changed = self.reduced != reduced;
        self.reduced = reduced;
        if matches!(self.phase, Phase::StartReform) || (changed && reduced) {
            if self.revealed() {
                self.phase = Phase::Hidden;
                self.fade = 1.0;
            } else {
                self.reform(now)?;
            }
            return Ok(true);
        }
        if !self.animating() || now <= self.last {
            return Ok(changed);
        }
        let Some(opacity) = self.opacity(now) else {
            return Ok(changed);
        };
        let dt = ((now - self.last) * 0.001).clamp(0.001, 0.05) as f32;
        self.last = now;
        self.step(dt, opacity);
        Ok(true)
    }

    fn opacity(&mut self, now: f64) -> Option<f64> {
        match self.phase {
            Phase::Idle if now + 0.1 < self.next => None,
            Phase::Idle => {
                self.next +=
                    (((now - self.next) / IDLE_INTERVAL).floor() + 1.0).max(1.0) * IDLE_INTERVAL;
                Some(1.0)
            }
            Phase::Dissolving(start) => {
                self.fade = spline(progress(now - start, FADE), (0.23, 1.0), (0.32, 1.0));
                let t = progress(now - start, DISSOLVE);
                if t >= 1.0 {
                    self.phase = Phase::Hidden;
                }
                Some(1.0 - t)
            }
            Phase::Reforming(start) => {
                let t = progress(now - start, REFORM);
                if t >= 1.0 {
                    self.phase = Phase::Idle;
                    self.next = now + IDLE_INTERVAL;
                }
                Some(1.0 - (1.0 - t).powi(3))
            }
            _ => None,
        }
    }

    fn step(&mut self, dt: f32, opacity: f64) {
        let input = DustStepInput {
            width: self.size.0,
            height: self.size.1,
            dt,
            is_dissolving: self.revealed(),
            dissolve_progress: 1.0 - opacity,
            reform_progress: opacity,
        };
        dust_particles_step(&mut self.particles, &input, &mut self.rng);
    }

    pub fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        origin: (f64, f64),
        pixels: &mut Vec<u32>,
    ) -> Result<()> {
        if let Some(text) = &self.text
            && !text.is_empty()
        {
            let opacity = canvas.target.opacity;
            canvas.target.opacity *= self.fade;
            let result = draw_preview(canvas, origin, text, 12.0 * (1.0 - self.fade));
            canvas.target.opacity = opacity;
            self.preview_size.set(Some(result?));
        }
        self.draw_dust_only(&mut canvas.target, origin, pixels)
    }

    pub fn draw_dust_only(
        &self,
        target: &mut Target<'_>,
        origin: (f64, f64),
        pixels: &mut Vec<u32>,
    ) -> Result<()> {
        if !matches!(self.phase, Phase::Hidden) {
            self.draw_dust(target, origin, pixels)?;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_sign_loss,
        reason = "Dust sizes are positive and bounded by the card"
    )]
    fn draw_dust(
        &self,
        target: &mut Target<'_>,
        (x, y): (f64, f64),
        pixels: &mut Vec<u32>,
    ) -> Result<()> {
        let scale = target.scale.clamp(1.0, 3.0);
        let size = self.preview_size.get().unwrap_or(self.size);
        let width = (size.0 * scale).round_ties_even().max(1.0) as usize;
        let height = (size.1 * scale).round_ties_even().max(1.0) as usize;
        let surface = DustRasterSurface {
            pixel_width: width,
            pixel_height: height,
            stride_pixels: width,
            dpi_scale: scale as f32,
        };
        pixels.resize(width * height, 0);
        dust_particles_rasterize_pbgra32(&self.particles, pixels, surface);
        let left = ((target.origin.0 + x) * target.scale).round() as i32;
        let top = ((target.origin.1 + y) * target.scale).round() as i32;
        let opacity_u16 = u16::from(crate::render::byte(target.opacity.clamp(0.0, 1.0) * 255.0));
        if opacity_u16 == 0 {
            return Ok(());
        }
        blend_dust_pixels(target, pixels, (left, top, width), opacity_u16)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Blended premultiplied channels clamp to 0..=255"
)]
fn blend_dust_pixels(
    target: &mut Target<'_>,
    pixels: &[u32],
    (left, top, width): (i32, i32, usize),
    opacity_u16: u16,
) -> Result<()> {
    for (i, &value) in pixels.iter().enumerate() {
        let [blue, green, red, alpha] = value.to_le_bytes();
        if alpha == 0 {
            continue;
        }
        let Ok(px) = u32::try_from(left + i32::try_from(i % width)?) else {
            continue;
        };
        let Ok(py) = u32::try_from(top + i32::try_from(i / width)?) else {
            continue;
        };
        if !target.clip.contains(px, py) {
            continue;
        }
        let Some(dst) = target.image.get_pixel_mut_checked(px, py) else {
            continue;
        };
        let eff_a = (u16::from(alpha) * opacity_u16 + 127) / 255;
        let inv = 255 - eff_a;
        for (ch, s) in dst.0[..3].iter_mut().zip([red, green, blue]) {
            let ps = (u16::from(s) * opacity_u16 + 127) / 255;
            *ch = ((u16::from(*ch) * inv + 127) / 255 + ps).min(255) as u8;
        }
    }
    Ok(())
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Blur radius is limited to 12 DIPs"
)]
fn draw_preview(
    canvas: &mut Canvas<'_>,
    (x, y): (f64, f64),
    text: &str,
    radius: f64,
) -> Result<(f64, f64)> {
    // Bound DirectWrite work for large clips. The viewport holds at most five rows.
    let preview = &text[..text.floor_char_boundary(4096)];
    let rows = canvas.font.private_lines(preview, 14.0, 182.0)?;
    let scale = canvas.target.scale;
    let blur = (radius * scale / 3.0).round() as i32;
    let mut width = 0.0_f64;
    for (i, line) in rows.iter().take(5).enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut label = canvas.font.private_label(line, 14.0)?;
        width = width.max(label.advance / scale);
        let center = (
            x + label.advance * 0.5 / scale,
            y + 12.0 + 19.0 * f64::from(u32::try_from(i)?),
        );
        let result = if canvas.target.opacity > 0.0 {
            blur_label(&mut label, blur)
                .and_then(|()| canvas.target.draw_label(&label, center, WHITE))
        } else {
            Ok(())
        };
        label.alpha.zeroize();
        result?;
    }
    let height = 4.0 + 19.0 * f64::from(u32::try_from(rows.len().clamp(1, 5))?);
    Ok((width.min(182.0), height))
}

fn blur_label(label: &mut Label, radius: i32) -> Result<()> {
    if radius < 1 || label.width == 0 || label.alpha.is_empty() {
        return Ok(());
    }
    let dims = [
        i32::try_from(label.width)?,
        i32::try_from(label.alpha.len() / label.width)?,
        radius,
    ];
    let mut scratch = Zeroizing::new(vec![0; label.alpha.len()]);
    for _ in 0..3 {
        box_blur_alpha(&mut label.alpha, &mut scratch, dims)?;
    }
    Ok(())
}
