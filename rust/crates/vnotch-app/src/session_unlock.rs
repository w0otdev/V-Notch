//! Windows session lock/unlock notifications and 3D padlock feedback overlay.

use std::f64::consts::PI;
use std::ptr::null_mut;

use image::RgbaImage;
use vnotch_core::platform::NotchView;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::core::w;

use crate::canvas::pixel_bound;
use crate::clock::Clip;
use crate::motion::Frame;
use crate::render::{WIDTH, byte};

pub(super) const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
pub(super) const WTS_SESSION_LOCK: usize = 7;
pub(super) const WTS_SESSION_UNLOCK: usize = 8;

const NOTIFY_FOR_THIS_SESSION: u32 = 0;
const UNLOCK_DEBOUNCE_MS: f64 = 2000.0;
const REVEAL_MS: f64 = 180.0;
const CLOSED_HOLD_MS: f64 = 350.0;
const OPEN_MS: f64 = 800.0;
const OPEN_END_MS: f64 = CLOSED_HOLD_MS + OPEN_MS;
const OPEN_HOLD_MS: f64 = 1100.0;
const FADE_START_MS: f64 = OPEN_END_MS + OPEN_HOLD_MS;
const FADE_MS: f64 = 250.0;
const TOTAL_MS: f64 = FADE_START_MS + FADE_MS;
const ARC_STEPS: usize = 12;
const SHACKLE_POINTS: usize = ARC_STEPS * 2 + 3;

type WtsRegisterFn = unsafe extern "system" fn(HWND, u32) -> i32;
type WtsUnregisterFn = unsafe extern "system" fn(HWND) -> i32;

pub(super) struct Registration {
    hwnd: HWND,
    module: HMODULE,
    unregister: WtsUnregisterFn,
}

impl Registration {
    pub(super) fn register(hwnd: HWND) -> Option<Self> {
        // SAFETY: Loads `wtsapi32.dll` strictly from System32 without CWD search.
        let module =
            unsafe { LoadLibraryExW(w!("wtsapi32.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        let Some((register_fn, unregister)) = resolve_wts_procs(module) else {
            // SAFETY: `module` was loaded above and is freed on lookup failure.
            let _ = unsafe { FreeLibrary(module) };
            return None;
        };
        // SAFETY: `hwnd` is the live UI-thread main window and `register_fn` is from `wtsapi32.dll`.
        if unsafe { register_fn(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
            // SAFETY: `module` was loaded above and registration failed.
            let _ = unsafe { FreeLibrary(module) };
            return None;
        }
        Some(Self {
            hwnd,
            module,
            unregister,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: Paired with `WTSRegisterSessionNotification` on the same UI thread;
        // `module` stays loaded until after `unregister` returns.
        unsafe {
            let _ = (self.unregister)(self.hwnd);
            let _ = FreeLibrary(self.module);
        }
    }
}

fn resolve_wts_procs(module: HMODULE) -> Option<(WtsRegisterFn, WtsUnregisterFn)> {
    // SAFETY: `module` is a live `wtsapi32.dll` handle; symbol names are NUL-terminated ASCII.
    let reg_sym = unsafe {
        GetProcAddress(
            module,
            c"WTSRegisterSessionNotification".as_ptr().cast::<u8>(),
        )
    }?;
    // SAFETY: `module` is a live `wtsapi32.dll` handle; symbol names are NUL-terminated ASCII.
    let unreg_sym = unsafe {
        GetProcAddress(
            module,
            c"WTSUnRegisterSessionNotification".as_ptr().cast::<u8>(),
        )
    }?;
    // SAFETY: Both exports match the documented Win32 `wtsapi32.dll` stdcall signatures.
    let register_fn = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, WtsRegisterFn>(reg_sym)
    };
    // SAFETY: Both exports match the documented Win32 `wtsapi32.dll` stdcall signatures.
    let unregister_fn = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, WtsUnregisterFn>(unreg_sym)
    };
    Some((register_fn, unregister_fn))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub(super) opacity: f64,
    pub(super) progress: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    pub(super) rect: [f64; 4],
    pub(super) radius: f64,
    pub(super) alpha: f64,
}

struct SavedSlot {
    clip: Clip,
    pixels: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Feedback {
    last_unlock_ms: Option<f64>,
    start_ms: Option<f64>,
    reduced_motion: bool,
    backup: Option<SavedSlot>,
}

impl Feedback {
    pub(super) fn on_lock(&mut self) {
        self.last_unlock_ms = None;
        self.stop();
    }

    pub(super) fn on_unlock(&mut self, now: f64, reduced_motion: bool) -> bool {
        if self
            .last_unlock_ms
            .is_some_and(|prev| now - prev < UNLOCK_DEBOUNCE_MS)
        {
            return false;
        }
        self.last_unlock_ms = Some(now);
        self.play(now, reduced_motion);
        true
    }

    pub(super) fn play(&mut self, now: f64, reduced_motion: bool) {
        self.start_ms = Some(now);
        self.reduced_motion = reduced_motion;
    }

    pub(super) fn stop(&mut self) {
        self.start_ms = None;
    }

    pub(super) fn discard_backup(&mut self) {
        self.backup = None;
    }

    pub(super) fn active(&self, now: f64) -> bool {
        self.start_ms.is_some_and(|start| {
            let elapsed = now - start;
            (0.0..TOTAL_MS).contains(&elapsed)
        })
    }

    pub(super) fn needs_surface_pass(&self, now: f64) -> bool {
        self.active(now) || self.backup.is_some()
    }

    pub(super) fn needs_tick(&self, now: f64) -> bool {
        self.animating(now) || (!self.active(now) && self.backup.is_some())
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        let Some(start) = self.start_ms else {
            return false;
        };
        let elapsed = now - start;
        if !(0.0..TOTAL_MS).contains(&elapsed) || self.reduced_motion {
            return false;
        }
        elapsed < REVEAL_MS
            || (CLOSED_HOLD_MS..OPEN_END_MS).contains(&elapsed)
            || (FADE_START_MS..TOTAL_MS).contains(&elapsed)
    }

    pub(super) fn deadline(&self, now: f64) -> Option<f64> {
        let start = self.start_ms?;
        let elapsed = now - start;
        if !(0.0..TOTAL_MS).contains(&elapsed) {
            return None;
        }
        if self.reduced_motion {
            return Some(start + TOTAL_MS);
        }
        if (REVEAL_MS..CLOSED_HOLD_MS).contains(&elapsed) {
            Some(start + CLOSED_HOLD_MS)
        } else if (OPEN_END_MS..FADE_START_MS).contains(&elapsed) {
            Some(start + FADE_START_MS)
        } else {
            None
        }
    }

    pub(super) fn sample(&self, now: f64) -> Option<Sample> {
        let start = self.start_ms?;
        let elapsed = now - start;
        if !(0.0..TOTAL_MS).contains(&elapsed) {
            return None;
        }
        if self.reduced_motion {
            return Some(Sample {
                opacity: 1.0,
                progress: 1.0,
            });
        }
        Some(sample_full_motion(elapsed))
    }

    pub(super) fn restore_backup(&mut self, surface: &mut RgbaImage) -> Option<Clip> {
        let saved = self.backup.take()?;
        let width = surface.width() as usize;
        let clip = clamp_clip(saved.clip, surface.width(), surface.height());
        let row_bytes = (clip.right - clip.left) as usize * 4;
        if row_bytes == 0 {
            return None;
        }
        let dst = surface.as_mut();
        let mut src_offset = 0usize;
        for row in clip.top..clip.bottom {
            let dst_offset = (row as usize * width + clip.left as usize) * 4;
            if let Some(src_slice) = saved.pixels.get(src_offset..src_offset + row_bytes) {
                dst[dst_offset..dst_offset + row_bytes].copy_from_slice(src_slice);
            }
            src_offset += row_bytes;
        }
        Some(clip)
    }

    pub(super) fn paint(
        &mut self,
        surface: &mut RgbaImage,
        frame: &Frame,
        (scale, island, now): (f64, bool, f64),
    ) -> Option<Clip> {
        let Some(sample) = self.sample(now) else {
            self.start_ms = None;
            return None;
        };
        let slot = slot_for_frame(frame, island)?;
        let opacity = sample.opacity * slot.alpha;
        if opacity <= 0.0 {
            return None;
        }
        let clip = slot_clip(slot.rect, scale, surface.width(), surface.height());
        if clip.left >= clip.right || clip.top >= clip.bottom {
            return None;
        }
        self.backup = Some(capture_slot(surface, clip));
        rasterize_padlock(surface, clip, slot, (scale, opacity, sample.progress));
        Some(clip)
    }
}

pub(super) fn union_clip(a: Clip, b: Clip) -> Clip {
    if a.left >= a.right || a.top >= a.bottom {
        return b;
    }
    if b.left >= b.right || b.top >= b.bottom {
        return a;
    }
    Clip {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn sample_full_motion(elapsed: f64) -> Sample {
    if elapsed < REVEAL_MS {
        Sample {
            opacity: (elapsed / REVEAL_MS).clamp(0.0, 1.0),
            progress: 0.0,
        }
    } else if elapsed < CLOSED_HOLD_MS {
        Sample {
            opacity: 1.0,
            progress: 0.0,
        }
    } else if elapsed < OPEN_END_MS {
        Sample {
            opacity: 1.0,
            progress: cubic_ease_in_out((elapsed - CLOSED_HOLD_MS) / OPEN_MS),
        }
    } else if elapsed < FADE_START_MS {
        Sample {
            opacity: 1.0,
            progress: 1.0,
        }
    } else {
        Sample {
            opacity: 1.0 - quad_ease_in_out((elapsed - FADE_START_MS) / FADE_MS),
            progress: 1.0,
        }
    }
}

fn cubic_ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - 4.0 * (1.0 - t).powi(3)
    }
}

fn quad_ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - 2.0 * (1.0 - t).powi(2)
    }
}

pub(super) fn slot_for_frame(frame: &Frame, island: bool) -> Option<Slot> {
    let top = 8.0 * frame.island_morph.unwrap_or_else(|| f64::from(island));
    if let Some(flying) = frame.flying_cover {
        let half = flying.size * 0.5;
        let x = f64::from(WIDTH) * 0.5 + flying.center.0 - half;
        let y = top + flying.center.1 - half;
        return (flying.alpha > 0.0 && half > 0.0).then_some(Slot {
            rect: [x, y, flying.size, flying.size],
            radius: flying.radius,
            alpha: flying.alpha,
        });
    }
    match frame.page {
        NotchView::Compact => compact_slot(frame, top, island),
        NotchView::Media => media_slot(frame, top, island),
        _ => None,
    }
}

fn compact_slot(frame: &Frame, top: f64, island: bool) -> Option<Slot> {
    let music = frame.music?;
    let alpha = music.cover_alpha * frame.peek.map_or(1.0, |peek| peek.cover_alpha);
    if frame.device.is_some()
        || frame.notification.is_some()
        || music.hide_cover
        || alpha <= 0.0
        || music.cover_scale <= 0.0
    {
        return None;
    }
    let geom = crate::compact_music::compact_geometry(frame, island)?;
    let (sx, sy) = geom.axes;
    let left = (f64::from(WIDTH) - frame.width) * 0.5;
    let [x, y, w, h] = geom.cover_rect;
    Some(Slot {
        rect: [left + x, top + y, w, h],
        radius: geom.cover_radius * sx.min(sy),
        alpha,
    })
}

fn media_slot(frame: &Frame, top: f64, island: bool) -> Option<Slot> {
    let alpha = frame.content_alpha * frame.cover_alpha;
    if alpha <= 0.0 || frame.cover_scale <= 0.0 {
        return None;
    }
    let left = (f64::from(WIDTH) - frame.expanded_width()) * 0.5 + frame.media_x;
    let y = top + frame.content_y + if island { 3.5 } else { 0.0 };
    let half = 51.0 * frame.cover_scale;
    Some(Slot {
        rect: [left + 63.0 - half, y + 78.5 - half, half * 2.0, half * 2.0],
        radius: 14.0 * frame.cover_scale,
        alpha,
    })
}

fn clamp_clip(clip: Clip, width: u32, height: u32) -> Clip {
    let left = clip.left.min(width);
    let right = clip.right.min(width).max(left);
    let top = clip.top.min(height);
    let bottom = clip.bottom.min(height).max(top);
    Clip {
        left,
        top,
        right,
        bottom,
    }
}

fn slot_clip(rect: [f64; 4], scale: f64, width: u32, height: u32) -> Clip {
    let [x, y, w, h] = rect;
    clamp_clip(
        Clip {
            left: pixel_bound((x * scale - 1.0).floor()),
            top: pixel_bound((y * scale - 1.0).floor()),
            right: pixel_bound(((x + w) * scale + 1.0).ceil()),
            bottom: pixel_bound(((y + h) * scale + 1.0).ceil()),
        },
        width,
        height,
    )
}

fn capture_slot(surface: &RgbaImage, clip: Clip) -> SavedSlot {
    let width = surface.width() as usize;
    let row_bytes = (clip.right - clip.left) as usize * 4;
    let rows = (clip.bottom - clip.top) as usize;
    let mut pixels = Vec::with_capacity(row_bytes * rows);
    let src = surface.as_raw();
    for row in clip.top..clip.bottom {
        let offset = (row as usize * width + clip.left as usize) * 4;
        pixels.extend_from_slice(&src[offset..offset + row_bytes]);
    }
    SavedSlot { clip, pixels }
}

pub(super) fn project_shackle_point(x: f64, y: f64, progress: f64) -> (f64, f64) {
    let cosine = (PI * progress.clamp(0.0, 1.0)).cos();
    (16.0 + (x - 16.0) * cosine, y)
}

fn eval_cubic(p: [(f64, f64); 4], t: f64) -> (f64, f64) {
    let u = 1.0 - t;
    let u2 = u * u;
    let t2 = t * t;
    let w0 = u2 * u;
    let w1 = 3.0 * u2 * t;
    let w2 = 3.0 * u * t2;
    let w3 = t2 * t;
    (
        w0 * p[0].0 + w1 * p[1].0 + w2 * p[2].0 + w3 * p[3].0,
        w0 * p[0].1 + w1 * p[1].1 + w2 * p[2].1 + w3 * p[3].1,
    )
}

fn shackle_polyline(progress: f64) -> [(f64, f64); SHACKLE_POINTS] {
    let proj = |x, y| project_shackle_point(x, y, progress);
    let left_arc = [
        proj(8.0, 7.0),
        proj(8.0, 4.790_861),
        proj(9.790_861, 3.0),
        proj(12.0, 3.0),
    ];
    let right_arc = [
        proj(12.0, 3.0),
        proj(14.209_139, 3.0),
        proj(16.0, 4.790_861),
        proj(16.0, 7.0),
    ];
    let mut pts = [(0.0, 0.0); SHACKLE_POINTS];
    pts[0] = proj(8.0, 10.0);
    for step in 0..=ARC_STEPS {
        let t = f64::from(u32::try_from(step).unwrap_or(0))
            / f64::from(u32::try_from(ARC_STEPS).unwrap_or(1));
        pts[1 + step] = eval_cubic(left_arc, t);
    }
    for step in 1..=ARC_STEPS {
        let t = f64::from(u32::try_from(step).unwrap_or(0))
            / f64::from(u32::try_from(ARC_STEPS).unwrap_or(1));
        pts[1 + ARC_STEPS + step] = eval_cubic(right_arc, t);
    }
    pts[SHACKLE_POINTS - 1] = proj(16.0, 10.0);
    pts
}

fn segment_distance_sq(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq <= f64::EPSILON {
        0.0
    } else {
        (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len_sq).clamp(0.0, 1.0)
    };
    let dx = p.0 - (a.0 + t * vx);
    let dy = p.1 - (a.1 + t * vy);
    dx * dx + dy * dy
}

fn rounded_rect_sdf(p: (f64, f64), center: (f64, f64), half: (f64, f64), radius: f64) -> f64 {
    let dx = (p.0 - center.0).abs() - (half.0 - radius);
    let dy = (p.1 - center.1).abs() - (half.1 - radius);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

pub(super) fn padlock_sdf(icon_x: f64, icon_y: f64, points: &[(f64, f64)]) -> f64 {
    let body = rounded_rect_sdf((icon_x, icon_y), (12.0, 16.0), (8.0, 6.0), 2.0);
    let mut best_sq = f64::INFINITY;
    for pair in points.windows(2) {
        best_sq = best_sq.min(segment_distance_sq((icon_x, icon_y), pair[0], pair[1]));
    }
    // Constant 2.0-unit round-cap stroke (radius 1.0) around the projected centerline.
    body.min(best_sq.sqrt() - 1.0)
}

struct IconMapping {
    origin: (f64, f64),
    icon_scale: f64,
    px_per_unit: f64,
}

impl IconMapping {
    fn from_slot(rect: [f64; 4], scale: f64) -> Self {
        let [x, y, w, h] = rect;
        let box_w = w.min(56.0);
        let box_h = h.min(56.0);
        let icon_scale = (box_w / 28.0).min(box_h / 24.0);
        let drawn_w = 28.0 * icon_scale;
        let drawn_h = 24.0 * icon_scale;
        Self {
            origin: (x + (w - drawn_w) * 0.5, y + (h - drawn_h) * 0.5),
            icon_scale,
            px_per_unit: icon_scale * scale,
        }
    }
}

fn rasterize_padlock(
    surface: &mut RgbaImage,
    clip: Clip,
    slot: Slot,
    (scale, opacity, progress): (f64, f64, f64),
) {
    let [x, y, w, h] = slot.rect;
    let center = ((x + w * 0.5) * scale, (y + h * 0.5) * scale);
    let half = (w * 0.5 * scale, h * 0.5 * scale);
    let radius = (slot.radius * scale).min(half.0.min(half.1));
    let map = IconMapping::from_slot(slot.rect, scale);
    let points = shackle_polyline(progress);
    for row in clip.top..clip.bottom {
        let py = f64::from(row) + 0.5;
        let icon_y = (py / scale - map.origin.1) / map.icon_scale;
        for col in clip.left..clip.right {
            let px = f64::from(col) + 0.5;
            let slot_cov = (0.5 - rounded_rect_sdf((px, py), center, half, radius)).clamp(0.0, 1.0);
            let alpha = slot_cov * opacity;
            if alpha <= 0.0 {
                continue;
            }
            let icon_x = (px / scale - map.origin.0) / map.icon_scale;
            let white_cov =
                (0.5 - padlock_sdf(icon_x, icon_y, &points) * map.px_per_unit).clamp(0.0, 1.0);
            blend_premultiplied(surface.get_pixel_mut(col, row), 255.0 * white_cov, alpha);
        }
    }
}

fn blend_premultiplied(pixel: &mut image::Rgba<u8>, white: f64, alpha: f64) {
    let inv = 1.0 - alpha;
    for ch in &mut pixel.0[..3] {
        *ch = byte(white * alpha + f64::from(*ch) * inv);
    }
    pixel[3] = byte(255.0 * alpha + f64::from(pixel[3]) * inv);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_feedback_follows_the_visible_thumbnail_instead_of_the_idle_shell() {
        let mut frame = Frame {
            page: NotchView::Compact,
            width: 230.0,
            height: 34.0,
            ..Default::default()
        };
        assert!(slot_for_frame(&frame, false).is_none());
        frame.music = Some(crate::compact_music::Pose {
            axes: (1.0, 1.0),
            alpha: 0.7,
            cover_alpha: 0.7,
            cover_scale: 0.8,
            hide_cover: false,
        });
        let slot = slot_for_frame(&frame, false).unwrap();
        assert!((slot.rect[2] - 17.6).abs() < 1e-6);
        assert!((slot.rect[1] + slot.rect[3] * 0.5 - 15.0).abs() < 1e-6);
        assert_eq!(slot.alpha, 0.7);
        frame.music.as_mut().unwrap().cover_alpha = 0.0;
        assert!(slot_for_frame(&frame, false).is_none());
    }

    #[test]
    fn unlock_overlay_uses_the_moving_cover_and_interpolated_island_top() {
        let frame = Frame {
            page: NotchView::Media,
            island_morph: Some(0.25),
            flying_cover: Some(crate::motion::FlyingCover {
                center: (-125.0, 40.0),
                size: 60.0,
                radius: 9.0,
                alpha: 0.75,
                shadow_opacity: 0.0,
                pin_size: 15.0,
            }),
            ..Default::default()
        };
        let slot = slot_for_frame(&frame, true).unwrap();
        assert_eq!(
            slot.rect,
            [f64::from(WIDTH) * 0.5 - 155.0, 12.0, 60.0, 60.0]
        );
        assert_eq!((slot.radius, slot.alpha), (9.0, 0.75));
    }

    #[test]
    fn unlock_timeline_eases_reveal_open_hold_fade_and_settles() {
        let mut fb = Feedback::default();
        fb.play(100.0, false);
        assert!(fb.active(100.0) && fb.animating(100.0));
        let mid_reveal = fb.sample(190.0).unwrap();
        assert!((mid_reveal.opacity - 0.5).abs() < 1e-9);
        assert!(mid_reveal.progress.abs() < 1e-9);
        assert!(!fb.animating(300.0));
        assert_eq!(fb.deadline(300.0), Some(450.0));
        let mid_open = fb.sample(850.0).unwrap();
        assert!((mid_open.opacity - 1.0).abs() < 1e-9);
        assert!((mid_open.progress - 0.5).abs() < 1e-9);
        assert!(!fb.animating(1500.0));
        assert_eq!(fb.deadline(1500.0), Some(2350.0));
        let mid_fade = fb.sample(2475.0).unwrap();
        assert!((mid_fade.opacity - 0.5).abs() < 1e-9);
        assert!((mid_fade.progress - 1.0).abs() < 1e-9);
        assert!(!fb.active(2600.0) && !fb.animating(2600.0));
        assert_eq!(fb.deadline(2600.0), None);
    }

    #[test]
    fn reduced_motion_holds_static_open_lock_and_settles() {
        let mut fb = Feedback::default();
        fb.play(50.0, true);
        assert!(fb.active(50.0) && !fb.animating(50.0));
        assert_eq!(fb.deadline(50.0), Some(2550.0));
        let sample = fb.sample(1200.0).unwrap();
        assert!((sample.opacity - 1.0).abs() < 1e-9);
        assert!((sample.progress - 1.0).abs() < 1e-9);
        assert!(!fb.active(2550.0));
        assert_eq!(fb.sample(2550.0), None);
    }

    #[test]
    fn lock_resets_debounce_and_unlock_debounces_within_two_seconds() {
        let mut fb = Feedback::default();
        assert!(fb.on_unlock(1000.0, false));
        assert!(!fb.on_unlock(2999.0, false));
        assert!(fb.on_unlock(3000.0, false));
        fb.on_lock();
        assert!(!fb.active(3050.0));
        assert!(fb.on_unlock(3100.0, false));
    }

    #[test]
    fn shackle_projection_pivots_around_x16_with_constant_stroke_edge_on() {
        assert!((project_shackle_point(16.0, 7.0, 0.5).0 - 16.0).abs() < 1e-9);
        assert!((project_shackle_point(8.0, 7.0, 0.0).0 - 8.0).abs() < 1e-9);
        assert!((project_shackle_point(8.0, 7.0, 0.5).0 - 16.0).abs() < 1e-9);
        assert!((project_shackle_point(8.0, 7.0, 1.0).0 - 24.0).abs() < 1e-9);
        let edge_on = shackle_polyline(0.5);
        assert!(padlock_sdf(16.0, 5.0, &edge_on) < -0.9);
        assert!(padlock_sdf(15.2, 5.0, &edge_on) < 0.0);
        assert!(padlock_sdf(16.8, 5.0, &edge_on) < 0.0);
        assert!(padlock_sdf(12.0, 16.0, &edge_on) < 0.0);
    }

    #[test]
    fn padlock_render_and_restore_roundtrips_cleanly_at_all_dpis() {
        let frame = Frame {
            page: NotchView::Media,
            width: 520.0,
            height: 154.0,
            content_alpha: 1.0,
            cover_alpha: 1.0,
            cover_scale: 1.0,
            ..Default::default()
        };
        for scale in [1.0, 1.25, 1.5] {
            let w = pixel_bound((f64::from(WIDTH) * scale).round());
            let h = pixel_bound((416.0 * scale).round());
            let original = RgbaImage::from_pixel(w, h, image::Rgba([40, 80, 120, 255]));
            let mut surface = original.clone();
            let mut fb = Feedback::default();
            fb.play(0.0, true);
            let clip = fb
                .paint(&mut surface, &frame, (scale, true, 500.0))
                .unwrap();
            assert!(clip.right > clip.left && clip.bottom > clip.top);
            assert!(surface != original);
            assert!(surface.pixels().all(|p| p[0] <= p[3] && p[1] <= p[3]));
            let restored = fb.restore_backup(&mut surface).unwrap();
            assert_eq!(
                (restored.left, restored.top, restored.right, restored.bottom),
                (clip.left, clip.top, clip.right, clip.bottom)
            );
            assert_eq!(surface, original);
        }
    }

    #[test]
    fn compact_unlock_slot_matches_hovered_geometry_for_notch_and_island() -> crate::Result<()> {
        for island in [false, true] {
            let mut view = crate::motion::MainView::new(crate::Layout {
                island,
                widget: true,
            })?;
            view.music.update(
                &vnotch_rust::sys::m10::MediaSnapshot {
                    is_playing: true,
                    track: "Track".into(),
                    ..Default::default()
                },
                0.0,
            );
            view.frame(1000.0);
            view.music.set_thumbnail_hovered(true, 1000.0);
            let hovered = view.frame(2500.0);
            let top = if island { 8.0 } else { 0.0 };
            let left = (f64::from(WIDTH) - hovered.width) * 0.5;
            let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
            let slot = slot_for_frame(&hovered, island).unwrap();
            let expected = [
                left + geom.cover_rect[0],
                top + geom.cover_rect[1],
                geom.cover_rect[2],
                geom.cover_rect[3],
            ];
            for (actual, want) in slot.rect.into_iter().zip(expected) {
                assert!((actual - want).abs() < 1e-6);
            }
            assert!((slot.radius - geom.cover_radius).abs() < 1e-6);
        }
        Ok(())
    }
}
