//! Shared premultiplied panels for the transparent auxiliary windows.
use crate::Result;
use crate::canvas::{Canvas, Rect, Target};
use crate::clock::Clip;
use crate::motion::{ButtonSpring, exponential, progress};
use crate::render::byte;
use crate::text::Font;
use image::{Rgba, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::imaging::blur::box_blur_alpha;
#[path = "dialogs_view.rs"]
mod view;
pub use view::DialogView;
pub(crate) use view::glass_button_lit;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct PointerFlags {
    pub hovered: bool,
    pub pressed: bool,
    pub reduced: bool,
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct ButtonMotion {
    pub hover: f64,
    pub press: f64,
    pub spring: ButtonSpring,
    pub now: f64,
}

pub(crate) fn step_scalar(
    value: &mut f64,
    active: bool,
    (in_s, out_s): (f64, f64),
    dt: f64,
) -> bool {
    let step = dt.max(0.0);
    if active {
        *value = (*value + step / in_s).min(1.0);
        *value < 1.0
    } else {
        *value = (*value - step / out_s).max(0.0);
        *value > 0.0
    }
}

pub(crate) fn ease_out_cubic(t: f64) -> f64 {
    let c = 1.0 - t.clamp(0.0, 1.0);
    1.0 - c * c * c
}

pub(crate) fn scaled_rect(rect: Rect, scale: f64) -> Rect {
    crate::motion::ButtonTransform::scaled(scale).rect(rect)
}

impl ButtonMotion {
    pub(crate) fn advance(&mut self, flags: PointerFlags, dt: f64) -> bool {
        self.advance_timed(flags, dt, [0.16, 0.20, 0.08, 0.15])
    }

    pub(crate) fn advance_timed(&mut self, flags: PointerFlags, dt: f64, timing: [f64; 4]) -> bool {
        self.spring
            .set(flags.hovered, flags.pressed, (self.now, flags.reduced));
        self.now += dt.max(0.0) * 1000.0;
        if flags.reduced {
            self.hover = if flags.hovered { 1.0 } else { 0.0 };
            self.press = if flags.pressed { 1.0 } else { 0.0 };
            return false;
        }
        let h = step_scalar(&mut self.hover, flags.hovered, (timing[0], timing[1]), dt);
        let p = step_scalar(&mut self.press, flags.pressed, (timing[2], timing[3]), dt);
        h || p || self.spring.animating(self.now)
    }

    pub(crate) fn moving(self, flags: PointerFlags) -> bool {
        if flags.reduced {
            return false;
        }
        let h = if flags.hovered { 1.0 } else { 0.0 };
        let p = if flags.pressed { 1.0 } else { 0.0 };
        self.spring.animating(self.now)
            || (self.hover - h).abs() > f64::EPSILON
            || (self.press - p).abs() > f64::EPSILON
    }

    pub(crate) fn hover_alpha(self) -> f64 {
        ease_out_cubic(self.hover)
    }

    pub(crate) fn press_alpha(self) -> f64 {
        ease_out_cubic(self.press)
    }

    pub(crate) fn scale(self, pressed_scale: f64) -> f64 {
        self.spring.scale(self.now, pressed_scale)
    }

    pub(crate) fn offset(self) -> (f64, f64) {
        self.spring.offset(self.now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Icon {
    #[default]
    Warning,
    Trash,
    Error,
    #[allow(
        dead_code,
        reason = "Part of the 5-icon dialog contract matched in dialogs_icons/dialogs_win32 and constructed in tests"
    )]
    Info,
    #[allow(
        dead_code,
        reason = "Part of the 5-icon dialog contract matched in dialogs_icons/dialogs_win32 and constructed in tests"
    )]
    Question,
}

#[derive(Default)]
pub struct Options {
    pub title: String,
    pub confirm: String,
    pub cancel: String,
    pub icon: Icon,
    pub danger: bool,
    pub detail: String,
    pub badge: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Cancel,
    Confirm,
    Link,
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub scale: f64,
    pub offset: f64,
    pub opacity: f64,
}

pub(crate) const CONFIRM_OPEN: f64 = 0.28;
pub(crate) const CONFIRM_CLOSE: f64 = 0.18;

pub struct Confirmation {
    pub options: Options,
    pub message: String,
    pub focus: Option<Hit>,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    space: Option<Hit>,
    motion: [ButtonMotion; 3],
    result: Option<bool>,
    elapsed: f64,
    reduced: bool,
    fps: f64,
}

fn hit_index(hit: Hit) -> usize {
    match hit {
        Hit::Cancel => 0,
        Hit::Confirm => 1,
        Hit::Link => 2,
    }
}

impl Confirmation {
    pub fn new(loc: &LocaleService, message: &str, mut options: Options, reduced: bool) -> Self {
        for (field, key) in [
            (&mut options.title, "dialog.confirm.title"),
            (&mut options.confirm, "dialog.confirm"),
            (&mut options.cancel, "dialog.cancel"),
        ] {
            if field.is_empty() {
                *field = loc.get(key);
            }
        }
        Self {
            options,
            message: message.into(),
            focus: None,
            hover: None,
            pressed: None,
            space: None,
            motion: [ButtonMotion::default(); 3],
            result: None,
            elapsed: 0.0,
            reduced,
            fps: 60.0,
        }
    }
    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = f64::from(fps.clamp(1, 550));
        self
    }
    pub fn period(&self) -> std::time::Duration {
        if self.animating() {
            let frame = 1.0 / self.fps;
            let period = if self.closing() {
                frame.min(0.25 - self.elapsed)
            } else {
                frame
            };
            std::time::Duration::from_secs_f64(period)
        } else {
            std::time::Duration::ZERO
        }
    }
    pub fn link(&self) -> Option<&str> {
        let text = self.options.detail.trim();
        let scheme = text.split_once(':')?.0;
        ((scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            && vnotch_core::security::launcher::validate_url(text).0)
            .then_some(text)
    }
    pub fn close(&mut self, confirmed: bool) {
        if self.result.is_none() {
            self.result = Some(confirmed);
            self.space = None;
            self.pressed = None;
            self.elapsed = 0.0;
        }
    }
    pub fn closing(&self) -> bool {
        self.result.is_some()
    }
    pub fn reduced(&self) -> bool {
        self.reduced
    }
    pub fn set_reduced(&mut self, reduced: bool) {
        if self.reduced == reduced {
            return;
        }
        self.elapsed = 1.0;
        self.reduced = true;
        self.step_buttons(0.0);
        self.reduced = reduced;
    }
    pub fn cancel_key(&mut self) -> bool {
        self.space.take().is_some()
    }
    pub(crate) fn activate(&mut self, hit: Hit) -> Hit {
        if hit != Hit::Link {
            self.close(hit == Hit::Confirm);
        }
        hit
    }
    pub fn space_up(&mut self) -> Option<Hit> {
        let hit = self.space.take()?;
        (self.focus == Some(hit) && !self.closing()).then(|| self.activate(hit))
    }
    pub fn key(&mut self, key: u16, shift: bool) -> Option<Hit> {
        if self.closing() {
            return None;
        }
        match key {
            27 => return Some(self.activate(Hit::Cancel)),
            13 => return Some(self.activate(self.focus.unwrap_or(Hit::Confirm))),
            32 if self.pressed.is_none() => self.space = self.focus,
            9 => {
                self.space = None;
                let link = self.link().is_some();
                self.focus = Some(match (self.focus, shift) {
                    (None | Some(Hit::Cancel), true) | (Some(Hit::Confirm), false) if link => {
                        Hit::Link
                    }
                    (None | Some(Hit::Link), true) | (Some(Hit::Cancel), _) => Hit::Confirm,
                    _ => Hit::Cancel,
                });
            }
            _ => {}
        }
        None
    }
    fn button_flags(&self, hit: Hit) -> PointerFlags {
        let hovered = self.hover == Some(hit);
        PointerFlags {
            hovered,
            pressed: hovered && self.pressed == Some(hit) || self.space == Some(hit),
            reduced: self.reduced,
        }
    }
    pub(crate) fn button_motion(&self, hit: Hit) -> ButtonMotion {
        let mut motion = self.motion[hit_index(hit)];
        if self.reduced {
            motion.advance(self.button_flags(hit), 0.0);
        }
        motion
    }
    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        let Some(hit) = self.pressed else {
            return false;
        };
        let flags = self.button_flags(hit);
        let motion = &mut self.motion[hit_index(hit)];
        motion.advance(flags, 0.0);
        motion.spring.drag(point)
    }
    fn step_buttons(&mut self, dt: f64) {
        for hit in [Hit::Cancel, Hit::Confirm, Hit::Link] {
            let flags = self.button_flags(hit);
            self.motion[hit_index(hit)].advance(flags, dt);
        }
    }
    fn window_animating(&self) -> bool {
        if self.closing() {
            self.elapsed < 0.25 && self.sampled() < 0.16
        } else {
            self.sampled() < CONFIRM_OPEN
        }
    }
    fn buttons_moving(&self) -> bool {
        [Hit::Cancel, Hit::Confirm, Hit::Link]
            .into_iter()
            .any(|hit| self.motion[hit_index(hit)].moving(self.button_flags(hit)))
    }
    pub fn advance(&mut self, dt: f64) -> Option<bool> {
        let step = dt.max(0.0);
        self.elapsed += step;
        self.step_buttons(step);
        self.result.filter(|_| !self.window_animating())
    }
    pub fn animating(&self) -> bool {
        self.window_animating() || (self.result.is_none() && self.buttons_moving())
    }
    fn sampled(&self) -> f64 {
        // WPF Timeline.DesiredFrameRate samples the last completed clock tick.
        if self.reduced {
            1.0
        } else {
            (self.elapsed * self.fps + 1e-9).floor() / self.fps
        }
    }
    pub fn pose(&self) -> Pose {
        confirmation_pose(self.sampled(), self.closing())
    }
}

pub(crate) fn confirmation_pose(t: f64, closing: bool) -> Pose {
    if closing {
        let ease = |duration| 1.0 - exponential(1.0 - progress(t, duration), 6.0);
        Pose {
            scale: 1.0 - 0.08 * ease(CONFIRM_CLOSE),
            offset: 8.0 * ease(CONFIRM_CLOSE),
            opacity: 1.0 - ease(0.16),
        }
    } else {
        let remain = 1.0 - exponential(progress(t, CONFIRM_OPEN), 6.0);
        Pose {
            scale: 1.0 - 0.1 * remain,
            offset: 12.0 * remain,
            opacity: exponential(progress(t, 0.22), 6.0),
        }
    }
}

pub(crate) fn canvas<'a>(image: &'a mut RgbaImage, font: &'a mut Font, scale: f64) -> Canvas<'a> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Canvas {
        font,
        target: Target {
            clip,
            image,
            origin: (0.0, 0.0),
            scale,
            opacity: 1.0,
        },
    }
}

pub(crate) fn inside([x, y, w, h]: Rect, point: (f64, f64)) -> bool {
    (x..x + w).contains(&point.0) && (y..y + h).contains(&point.1)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "DIP sizes are positive and bounded by the window dimensions"
)]
pub(crate) fn pixels(dip: f64, scale: f64) -> u32 {
    (dip * scale).round() as u32
}

pub(crate) struct Panel {
    pub size: (f64, f64),
    pub margin: f64,
    pub radius: f64,
    pub background: [u8; 2],
    pub border: u8,
    pub shadow: (f64, f64, f64),
}

impl Panel {
    pub fn draw(&self, scale: f64) -> Result<RgbaImage> {
        self.rasterize(scale, false)
    }
    pub fn layers(&self, scale: f64) -> Result<RgbaImage> {
        self.rasterize(scale, true)
    }
    fn shadow_image(
        &self,
        mut image: RgbaImage,
        mut shadow: Vec<u8>,
        (scale, layers): (f64, bool),
    ) -> Result<RgbaImage> {
        let (w, h) = image.dimensions();
        let (blur, depth, _) = self.shadow;
        let mut scratch = vec![0; shadow.len()];
        let mut radii = [0; 3];
        vnotch_core::glass::gaussian_box_radii(blur * scale / 3.0, 3, &mut radii)?;
        for radius in radii {
            box_blur_alpha(
                &mut shadow,
                &mut scratch,
                [w.try_into()?, h.try_into()?, radius],
            )?;
        }
        let offset = pixels(depth, scale) as usize * w as usize;
        for (p, s) in image.pixels_mut().skip(offset).zip(shadow) {
            if layers {
                p[3] = s;
                continue;
            }
            p[3] = byte(f64::from(p[3]) + f64::from(255 - p[3]) * f64::from(s) / 255.0);
        }
        Ok(image)
    }

    fn distance((dx, dy): (f64, f64)) -> f64 {
        if dx.min(dy) <= 0.0 {
            dx.max(dy)
        } else {
            (dx * dx + dy * dy).sqrt()
        }
    }

    fn shadow_byte(base: f64, opacity: f64, layers: bool) -> u8 {
        if layers {
            byte((base * 255.0 * opacity).floor())
        } else {
            byte(base * 255.0 * opacity)
        }
    }

    fn rasterize(&self, scale: f64, layers: bool) -> Result<RgbaImage> {
        let (w, h) = (pixels(self.size.0, scale), pixels(self.size.1, scale));
        let mut image = RgbaImage::new(w, h);
        let opacity = self.shadow.2;
        let mut shadow = vec![0; w as usize * h as usize];
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let corner = (self.margin + self.radius) * scale;
        let [grey, alpha] = self.background.map(f64::from);
        let edge = f64::from(self.border) / 255.0;
        for (i, (x, y, p)) in image.enumerate_pixels_mut().enumerate() {
            let dx = (f64::from(x) + 0.5 - cx).abs() - cx + corner;
            let dy = (f64::from(y) + 0.5 - cy).abs() - cy + corner;
            let dist = Self::distance((dx, dy));
            let d = self.radius * scale + 0.5 - dist;
            let outer = d.clamp(0.0, 1.0);
            let inner = (d - scale).clamp(0.0, 1.0);
            let base = outer * alpha / 255.0;
            shadow[i] = Self::shadow_byte(base, opacity, layers);
            let fill = inner * alpha / 255.0;
            let stroke = edge * (outer - inner);
            let coverage = fill + base * (1.0 - fill);
            let color = byte(grey * coverage * (1.0 - stroke) + 255.0 * stroke);
            if layers {
                // Grayscale ink, rear border, foreground and drop shadow.
                // Store masks until the two independent opacity clocks are applied.
                *p = Rgba([color, byte(base * 255.0), byte((fill + stroke) * 255.0), 0]);
                continue;
            }
            *p = Rgba([
                color,
                color,
                color,
                byte((coverage * (1.0 - stroke) + stroke) * 255.0),
            ]);
        }
        self.shadow_image(image, shadow, (scale, layers))
    }
}

fn coord(i: u32, origin: f64, last: u32, scale: f64) -> (usize, usize, u32) {
    let pos = (f64::from(i) + 0.5 - origin) / scale - 0.5;
    let lower = pixels(pos.floor(), 1.0).min(last);
    let next = (lower + 1).min(last);
    let weight = pixels((pos - f64::from(lower)).clamp(0.0, 1.0), 256.0);
    (lower as usize, next as usize, weight)
}

fn lerp(a: [u8; 4], b: [u8; 4], weight: u32) -> [u8; 4] {
    std::array::from_fn(|i| {
        let sum = u32::from(a[i]) * (256 - weight) + u32::from(b[i]) * weight;
        (sum + 128).to_le_bytes()[1]
    })
}

// Fixed-point bilinear sampling as in settings_page_turn::Scanline. Keep
// transformed premultiplied pixels in the original, unscaled HWND bounds.
pub(crate) fn scale_layer(
    src: &RgbaImage,
    dst: &mut RgbaImage,
    ((sx, sy), offset): ((f64, f64), (f64, f64)),
    map: impl Fn([u8; 4]) -> [u8; 4],
) {
    let (width, height) = src.dimensions();
    debug_assert_eq!(src.dimensions(), dst.dimensions());
    let columns = (0..width)
        .map(|x| coord(x, offset.0, width - 1, sx))
        .collect::<Vec<_>>();
    let stride = width as usize;
    let left = pixels(offset.0, 1.0).min(width) as usize;
    let right = pixels(offset.0 + sx * f64::from(width), 1.0).min(width) as usize;
    let top = pixels(offset.1, 1.0);
    let bottom = pixels(offset.1 + sy * f64::from(height), 1.0);
    let rows = src.as_raw().as_chunks::<4>().0;
    for (y, row) in (0..height).zip(dst.as_mut().as_chunks_mut::<4>().0.chunks_exact_mut(stride)) {
        if y < top || y >= bottom {
            row.fill([0; 4]);
            continue;
        }
        row[..left].fill([0; 4]);
        row[right..].fill([0; 4]);
        let (above, below, t) = coord(y, offset.1, height - 1, sy);
        let a = &rows[above * stride..][..stride];
        let b = &rows[below * stride..][..stride];
        for (p, &(x, right, u)) in row[left..right].iter_mut().zip(&columns[left..right]) {
            let sample = if a[x] == a[right] && a[x] == b[x] && a[x] == b[right] {
                a[x]
            } else {
                lerp(lerp(a[x], a[right], u), lerp(b[x], b[right], u), t)
            };
            *p = map(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localized_auxiliary_windows_use_valid_premultiplied_surfaces() -> Result<()> {
        use crate::changelog::{History, HistoryView};
        use crate::update::ProgressView;
        use std::time::Duration;
        let loc = LocaleService::new(&[]);
        for &(language, _, _, _) in &crate::onboarding::LANGUAGES {
            loc.set_language(language);
            let mut history = History::default();
            history.show("1.0.0", false);
            for dpi in [96, 120, 144] {
                let mut progress = ProgressView::new(dpi, &loc)?;
                progress.draw(&loc.get("update.preparing"), None, 0.42)?;
                let mut page = HistoryView::new(dpi, 652.0, 544.0)?;
                page.draw(
                    &mut history,
                    (&loc, [216, 219, 224]),
                    (Duration::ZERO, 0.0, false),
                )?;
                let dialog = Confirmation::new(
                    &loc,
                    &loc.get("settings.reset.confirm"),
                    Options::default(),
                    true,
                );
                let mut view =
                    DialogView::new(dpi, &dialog, [[216, 219, 224], [235; 3], [34, 37, 45]])?;
                view.draw(&dialog)?;
                for surface in [&progress.image, &view.image, &page.image] {
                    assert!(
                        surface
                            .pixels()
                            .all(|p| p.0[..3].iter().all(|&c| c <= p[3])),
                        "{language} {dpi}"
                    );
                }
            }
        }
        Ok(())
    }
    #[test]
    fn space_waits_for_release_and_never_confirms_after_focus_loss() {
        let loc = LocaleService::new(&[]);
        let mut d = Confirmation::new(&loc, "test", Options::default(), true);
        assert_eq!(d.key(9, true), None);
        assert_eq!(d.focus, Some(Hit::Confirm));
        assert_eq!(d.key(32, false), None);
        assert_eq!(d.advance(0.0), None);
        assert_eq!(d.button_motion(Hit::Confirm).press, 1.0);
        d.cancel_key();
        assert_eq!(d.space_up(), None);
        assert_eq!(d.key(32, false), None);
        assert_eq!(d.key(9, false), None);
        assert_eq!(d.space_up(), None);
        assert_eq!(d.advance(0.0), None);
        assert_eq!(d.key(32, false), None);
        assert_eq!(d.space_up(), Some(Hit::Cancel));
        assert_eq!(d.advance(0.0), Some(false));
    }

    #[test]
    fn keyboard_activates_a_detail_url_without_answering_the_question() {
        let loc = LocaleService::new(&[]);
        let options = Options {
            detail: "https://example.org/".into(),
            ..Default::default()
        };
        let mut d = Confirmation::new(&loc, "test", options, false);
        assert_eq!(d.key(9, true), None);
        assert_eq!(d.focus, Some(Hit::Link));
        assert_eq!(d.key(13, false), Some(Hit::Link));
        assert_eq!(d.advance(0.3), None);
        assert_eq!(d.key(9, false), None);
        assert_eq!(d.focus, Some(Hit::Cancel));
        assert_eq!(d.key(27, false), Some(Hit::Cancel));
        assert_eq!(d.key(13, false), None);
        d.set_reduced(true);
        assert_eq!(d.advance(0.0), Some(false));
    }

    #[test]
    fn closing_at_low_fps_honors_the_quarter_second_fallback() {
        let loc = LocaleService::new(&[]);
        let mut d = Confirmation::new(&loc, "test", Options::default(), false).with_fps(1);
        d.close(false);
        assert!(d.period() <= std::time::Duration::from_millis(250));
        assert_eq!(d.advance(0.25), Some(false));
    }

    #[test]
    fn resuming_animation_after_a_reduced_open_keeps_the_dialog_visible() {
        let loc = LocaleService::new(&[]);
        let mut dialog = Confirmation::new(&loc, "question", Options::default(), true);
        dialog.set_reduced(false);
        assert_eq!(dialog.pose().opacity, 1.0);
        assert!(!dialog.animating());
    }

    #[test]
    fn low_refresh_waits_for_the_last_sample_before_becoming_idle() {
        let loc = LocaleService::new(&[]);
        let mut dialog = Confirmation::new(&loc, "test", Options::default(), false).with_fps(30);
        assert_eq!(dialog.advance(0.281), None);
        assert!(dialog.animating());
        assert_eq!(dialog.advance(0.019), None);
        assert_eq!(dialog.pose().scale, 1.0);
        assert!(!dialog.animating());
        dialog.close(true);
        assert_eq!(dialog.advance(0.161), None);
        assert_eq!(dialog.advance(0.006), Some(true));
    }

    #[test]
    fn tab_and_enter_choose_cancel_and_first_result_wins() {
        let loc = LocaleService::new(&[]);
        let mut dialog = Confirmation::new(&loc, "test", Options::default(), false);
        assert_eq!(dialog.key(9, false), None);
        assert_eq!(dialog.key(13, false), Some(Hit::Cancel));
        assert_eq!(dialog.key(13, false), None);
        assert_eq!(dialog.advance(0.15), None);
        assert_eq!(dialog.advance(0.02), Some(false));
        let mut dialog = Confirmation::new(&loc, "test", Options::default(), true);
        assert_eq!(dialog.key(13, false), Some(Hit::Confirm));
        assert_eq!(dialog.advance(0.0), Some(true));
    }

    #[test]
    fn dialog_buttons_hover_and_press_animate_and_settle_to_idle() {
        let loc = LocaleService::new(&[]);
        let mut dialog = Confirmation::new(&loc, "test", Options::default(), false);
        dialog.advance(0.30);
        assert!(!dialog.animating());
        dialog.hover = Some(Hit::Confirm);
        assert!(dialog.animating());
        dialog.advance(0.08);
        let mid = dialog.button_motion(Hit::Confirm).hover_alpha();
        assert!(mid > 0.0 && mid < 1.0);
        dialog.advance(0.10);
        assert!(!dialog.animating());
        assert!((dialog.button_motion(Hit::Confirm).hover_alpha() - 1.0).abs() < 1e-9);
        assert!(dialog.button_motion(Hit::Confirm).scale(0.986) > 1.0);
        dialog.pressed = Some(Hit::Confirm);
        assert!(dialog.animating());
        dialog.advance(0.04);
        let scale = dialog.button_motion(Hit::Confirm).scale(0.986);
        assert!(scale < 1.0 && scale > 0.986);
        dialog.advance(0.18);
        assert!((dialog.button_motion(Hit::Confirm).scale(0.986) - 0.986).abs() < 1e-9);
        assert!(!dialog.animating());
        dialog.pressed = None;
        dialog.hover = None;
        assert!(dialog.animating());
        dialog.advance(0.10);
        assert!(dialog.button_motion(Hit::Confirm).scale(0.986) > 1.0);
        dialog.advance(0.18);
        assert!(!dialog.animating());
        assert_eq!(dialog.period(), std::time::Duration::ZERO);
    }

    #[test]
    fn dialog_pill_buttons_have_zero_pixels_outside_rounded_corners() -> Result<()> {
        for dpi in [96, 120, 144] {
            let scale = f64::from(dpi) / 96.0;
            let mut image = RgbaImage::from_pixel(300, 100, Rgba([5, 5, 5, 255]));
            let mut font = Font::animated(dpi, crate::text::Weight::Bold)?;
            let mut c = canvas(&mut image, &mut font, scale);
            let rect = [20.0, 12.0, 160.0, 44.0];
            glass_button_lit(&mut c, rect, [217, 56, 58], 1.0);
            let r = 22.0 * scale;
            let left = 20.0 * scale;
            let top = 12.0 * scale;
            let right = 180.0 * scale;
            let bottom = 56.0 * scale;
            for (x, y, p) in image.enumerate_pixels() {
                let dx = (left + r - (f64::from(x) + 0.5)).max(f64::from(x) + 0.5 - right + r);
                let dy = (top + r - (f64::from(y) + 0.5)).max(f64::from(y) + 0.5 - bottom + r);
                if dx > 0.0 && dy > 0.0 && dx.hypot(dy) > r + 0.6 {
                    assert_eq!(p.0, [5, 5, 5, 255], "corner bleed at {dpi}dpi ({x},{y})");
                }
            }
        }
        Ok(())
    }
}
