use super::{Frame, HIT_AREA, NotchView, Result, StatusMenus, Surface};
use crate::menu_motion::{
    SWITCH_BLUR, SWITCH_REDUCED, ScrollPress, Scrollbar, StatusMenuHandoff, StatusMenuMorph,
    SwitchContext, crop_status_content, in_menu_surface, smooth_wheel_step,
};
use crate::power::{Snapshot, query};
use crate::power_view::{Action, LEFT, Menu, TOP, View, WIDTH};
use crossbeam_channel::{Receiver, TryRecvError};
use std::{io, ptr};
use vnotch_core::audio::InteractionCue;
use vnotch_core::foundation::math::{MenuSurfaceMotionState, step_menu_surface};
use vnotch_core::platform::round_to_i32_ties_even as round;
use vnotch_core::power::BatterySnapshot;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_END, VK_ESCAPE,
    VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, IsWindow, LoadCursorW, MSG, PostMessageW, RegisterClassW,
    SW_SHOW, SW_SHOWNORMAL, SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows_sys::core::w;

type BatteryKey = (String, String, i32, bool, bool, bool);

fn battery_key(reading: Option<&BatterySnapshot>) -> Option<BatteryKey> {
    reading.map(|r| {
        (
            r.device_id.clone(),
            r.device_name.clone(),
            r.percentage,
            r.is_plugged_in,
            r.is_charging,
            r.has_battery,
        )
    })
}

fn filter_hit(hit: Option<Action>, pending: bool) -> Option<Action> {
    if pending && matches!(hit, Some(Action::Plan(_))) {
        None
    } else {
        hit
    }
}

pub(super) const STATUS_CLOSE_MS: f64 = 140.0;
#[cfg(test)]
const MAX_GLIDE_OFFSET_DIP: f64 = 240.0;

#[derive(Clone, Copy, Debug)]
pub(super) struct CloseFade {
    start: f64,
    from_opacity: f64,
}

impl CloseFade {
    pub(super) fn paint(
        self,
        (pose, bounds): (&mut MenuSurfaceMotionState, Option<RECT>),
        (hwnd, surface): (HWND, &mut Option<Surface<()>>),
        ((morph, image), (now, scale)): ((&StatusMenuMorph, &image::RgbaImage), (f64, f64)),
    ) -> Result<bool> {
        if self.step(pose, now) {
            return Ok(true);
        }
        let Some(bounds) = bounds else {
            return Ok(true);
        };
        paint_closing(
            hwnd,
            surface,
            morph.presented(image),
            (bounds, *pose, scale),
        )?;
        Ok(false)
    }

    pub(super) fn start(pose: MenuSurfaceMotionState, now: f64) -> Self {
        Self {
            start: now,
            from_opacity: pose.opacity.clamp(0.0, 1.0),
        }
    }

    pub(super) fn step(self, pose: &mut MenuSurfaceMotionState, now: f64) -> bool {
        let t = crate::motion::progress(now - self.start, STATUS_CLOSE_MS);
        let eased = 1.0 - (1.0 - t).powi(2);
        pose.opacity = (self.from_opacity * (1.0 - eased)).clamp(0.0, 1.0);
        pose.scale_x = 1.0;
        pose.scale_y = 1.0;
        t >= 1.0
    }
}

pub(super) struct OutgoingWindow(HWND);

impl OutgoingWindow {
    pub(super) fn take(hwnd: &mut HWND) -> Option<Self> {
        let raw = std::mem::replace(hwnd, ptr::null_mut());
        (!raw.is_null()).then_some(Self(raw))
    }
}

impl Drop for OutgoingWindow {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The outgoing status popup HWND was created and transferred on this UI thread.
            unsafe {
                if IsWindow(self.0) != 0 {
                    DestroyWindow(self.0);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CursorKind {
    Arrow = 0,
    Hand = 1,
    IBeam = 2,
}

fn cursor_resource(tag: isize) -> *const u16 {
    match tag {
        1 => IDC_HAND,
        2 => IDC_IBEAM,
        _ => IDC_ARROW,
    }
}

pub(super) fn set_cursor(hwnd: HWND, kind: CursorKind) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: GWLP_USERDATA on status popups stores only a CursorKind tag (0..=2).
    unsafe {
        let tag = kind as isize;
        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != tag {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, tag);
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(tag)));
        }
    }
}

unsafe extern "system" fn status_popup_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Reads only our integer CursorKind tag and forwards other messages.
    unsafe {
        if msg == WM_SETCURSOR && u32::try_from(l & 0xffff) == Ok(HTCLIENT) {
            let tag = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(tag)));
            return 1;
        }
        if msg == WM_CAPTURECHANGED || msg == WM_CANCELMODE {
            PostMessageW(hwnd, super::RELEASE, 0, 0);
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

pub(super) fn end_drag(hwnd: HWND, grip: &mut Option<f64>) {
    // SAFETY: GetCapture only queries the calling UI thread's capture window.
    if grip.take().is_some() && unsafe { GetCapture() } == hwnd {
        // SAFETY: The capture check above confirmed this popup owns capture on the UI thread.
        unsafe {
            ReleaseCapture();
        }
    }
}

pub(super) fn scroll_pointer(
    hwnd: HWND,
    grip: &mut Option<f64>,
    (bar, offset): (Option<Scrollbar>, f64),
    (message, point): (u32, (f64, f64)),
) -> Option<f64> {
    if let Some(held) = *grip {
        // SAFETY: Capture belongs to this UI thread. Ignore stale release notifications.
        if unsafe { GetCapture() } != hwnd {
            *grip = None;
            return None;
        }
        let target = bar.map_or(offset, |bar| bar.drag(held, point.1));
        if message == WM_LBUTTONUP || bar.is_none() {
            end_drag(hwnd, grip);
        }
        return Some(target);
    }
    let bar = bar.filter(|b| message == WM_LBUTTONDOWN && b.contains(point))?;
    match bar.press(point.1) {
        ScrollPress::Move(delta) => Some(offset + delta),
        ScrollPress::Grip(value) => {
            // SAFETY: WM_LBUTTONDOWN was delivered to this popup on its UI thread.
            unsafe {
                SetCapture(hwnd);
            }
            *grip = Some(value);
            Some(offset)
        }
    }
}

pub(super) fn wheel_point(
    bounds: Option<RECT>,
    point: POINT,
    scale: f64,
    motion: MenuSurfaceMotionState,
) -> Option<(f64, f64)> {
    let rect = bounds?;
    if !(rect.left..rect.right).contains(&point.x) || !(rect.top..rect.bottom).contains(&point.y) {
        return None;
    }
    Some((
        LEFT + f64::from(point.x - rect.left) / (scale * motion.scale_x),
        TOP + f64::from(point.y - rect.top) / (scale * motion.scale_y),
    ))
}

pub(super) fn rect_dips(bounds: RECT, scale: f64) -> [f64; 4] {
    let inv = 1.0 / scale.max(0.5);
    [
        f64::from(bounds.left) * inv,
        f64::from(bounds.top) * inv,
        f64::from((bounds.right - bounds.left).max(1)) * inv,
        f64::from((bounds.bottom - bounds.top).max(1)) * inv,
    ]
}

pub(super) fn capture_handoff(
    (image, glass_opacity): (&image::RgbaImage, Option<f64>),
    (bounds, scale): (RECT, f64),
    pose: MenuSurfaceMotionState,
    velocity: [f64; 4],
) -> StatusMenuHandoff {
    let mut rect = rect_dips(bounds, scale);
    let unscaled = (
        rect[2] / pose.scale_x.max(0.1),
        rect[3] / pose.scale_y.max(0.1),
    );
    rect[2] = unscaled.0;
    rect[3] = unscaled.1;
    StatusMenuHandoff {
        outgoing_snapshot: crop_status_content(image, unscaled, scale, glass_opacity),
        forward: true,
        rect,
        velocity,
        pose,
    }
}

pub(super) fn switch_context(
    target: RECT,
    (scale, now_ms): (f64, f64),
    (blur, reduced): (bool, bool),
) -> SwitchContext {
    let mut flags = 0_u8;
    if blur && !reduced {
        flags |= SWITCH_BLUR;
    }
    if reduced {
        flags |= SWITCH_REDUCED;
    }
    SwitchContext {
        target: rect_dips(target, scale),
        scale,
        now_ms,
        flags,
    }
}

pub(super) fn opening_handoff(
    handoff: Option<StatusMenuHandoff>,
    reduced: bool,
) -> (MenuSurfaceMotionState, Option<StatusMenuHandoff>) {
    let active = (!reduced).then_some(handoff).flatten();
    let motion = active
        .as_ref()
        .map_or_else(|| initial_motion(reduced), |h| h.pose);
    (motion, active)
}

#[cfg(test)]
pub(super) fn glide_motion(old_x: i32, new_x: i32, scale: f64) -> MenuSurfaceMotionState {
    let dx = (f64::from(old_x - new_x) / scale.max(0.5))
        .clamp(-MAX_GLIDE_OFFSET_DIP, MAX_GLIDE_OFFSET_DIP);
    MenuSurfaceMotionState {
        scale_x: 1.0,
        scale_y: 1.0,
        x: dx,
        y: 0.0,
        opacity: 1.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}

pub(super) fn close_pos(bounds: RECT, scale: f64) -> POINT {
    POINT {
        x: bounds.left - round(LEFT * scale),
        y: bounds.top - round(TOP * scale),
    }
}

pub(super) fn paint_closing(
    hwnd: HWND,
    surface: &mut Option<Surface<()>>,
    image: &image::RgbaImage,
    (bounds, pose, scale): (RECT, MenuSurfaceMotionState, f64),
) -> Result<()> {
    let first = upload(surface, image, pose, scale)?;
    let layer = surface.as_ref().ok_or("Missing closing menu surface")?;
    let pos = close_pos(bounds, scale);
    layer.show_at(hwnd, pos, crate::render::byte(255.0 * pose.opacity))?;
    if first {
        show(hwnd);
    }
    Ok(())
}

pub(super) fn repeat_activation(msg: &MSG) -> bool {
    msg.message == WM_KEYDOWN
        && msg.lParam & (1 << 30) != 0
        && matches!(u16::try_from(msg.wParam), Ok(VK_RETURN | VK_SPACE))
}

pub(super) fn is_status_input(message: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_CHAR, WM_RBUTTONUP};
    matches!(
        message,
        WM_CLOSE
            | super::RELEASE
            | WM_KEYDOWN
            | WM_CHAR
            | WM_MOUSEMOVE
            | super::WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONUP
            | WM_MOUSEWHEEL
    )
}

pub(super) struct Popup {
    pub hwnd: HWND,
    menu: Menu,
    view: View,
    surface: Option<Surface<()>>,
    worker: Option<Receiver<Snapshot>>,
    pressed: Option<Action>,
    grip: Option<f64>,
    scroll_target: f64,
    last_battery: Option<BatteryKey>,
    motion: MenuSurfaceMotionState,
    handoff: Option<StatusMenuHandoff>,
    outgoing: Option<OutgoingWindow>,
    morph: StatusMenuMorph,
    glass: super::glass_win32::MenuGlass,
    closing: Option<CloseFade>,
    last_bounds: Option<RECT>,
    last: f64,
    settled: bool,
    dirty: bool,
    tracking_leave: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_plans_finishes_with_a_draw_of_the_settled_state() -> Result<()> {
        let mut popup = Popup::new(
            std::ptr::null_mut(),
            View::new(96)?,
            (initial_motion(true), None, 0.0, true),
            None,
        );
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        popup.view.draw(&popup.menu, None, &locale, "default")?;
        let initial = popup.view.height;
        popup.menu.snapshot.plans.push(crate::power::Plan {
            id: 1,
            name: "Balanced".into(),
        });
        popup.view.draw(&popup.menu, None, &locale, "default")?;
        popup.advance(12.0, true);
        popup.view.draw(&popup.menu, None, &locale, "default")?;
        assert!(popup.view.height > initial);
        assert!(!popup.view.animating());
        Ok(())
    }

    #[test]
    fn holding_an_activation_key_cannot_retrigger_a_flyout_toggle() {
        let mut msg = MSG {
            message: WM_KEYDOWN,
            wParam: usize::from(VK_SPACE),
            ..MSG::default()
        };
        assert!(!repeat_activation(&msg));
        msg.lParam = 1 << 30;
        assert!(repeat_activation(&msg));
        msg.wParam = usize::from(VK_RETURN);
        assert!(repeat_activation(&msg));
        msg.wParam = usize::from(VK_DOWN);
        assert!(!repeat_activation(&msg));
    }

    #[test]
    fn wheel_coordinates_follow_the_scaled_content_on_negative_monitors() {
        let bounds = RECT {
            left: -900,
            top: 70,
            right: -500,
            bottom: 470,
        };
        let motion = initial_motion(true);
        assert_eq!(
            wheel_point(Some(bounds), POINT { x: -870, y: 130 }, 1.5, motion),
            Some((LEFT + 20.0, TOP + 40.0))
        );
        assert_eq!(
            wheel_point(Some(bounds), POINT { x: -500, y: 100 }, 1.5, motion),
            None
        );
    }

    #[test]
    fn battery_source_name_changes_invalidate_the_popup() {
        let mut reading = BatterySnapshot {
            device_id: "bt".into(),
            device_name: "Headset".into(),
            ..Default::default()
        };
        let old = battery_key(Some(&reading));
        reading.device_name = "Speaker".into();
        assert_ne!(old, battery_key(Some(&reading)));
    }

    #[test]
    fn scaled_panel_stays_inside_negative_monitor() {
        let work = RECT {
            left: -1920,
            top: -120,
            right: 0,
            bottom: 900,
        };
        let mut pos = POINT { x: -100, y: 820 };
        let panel = fit_panel(&mut pos, work, (1.15, 1.185), (WIDTH, 212.0));
        assert_eq!((panel.right, panel.bottom), (0, 900));
        assert_eq!(panel.left, pos.x + 28);
        assert_eq!(panel.top, pos.y + 24);
        pos = POINT { x: -2200, y: -500 };
        let panel = fit_panel(&mut pos, work, (1.15, 1.185), (WIDTH, 212.0));
        assert_eq!((panel.left, panel.top), (-1920, -120));
    }

    #[test]
    fn initial_motion_snaps_under_reduced_motion_and_filters_pending_plan_hits() {
        let normal = initial_motion(false);
        assert_eq!(
            (normal.scale_x, normal.y, normal.opacity),
            (0.92, -4.0, 0.0)
        );
        let reduced = initial_motion(true);
        assert_eq!(
            (reduced.scale_x, reduced.scale_y, reduced.y, reduced.opacity),
            (1.0, 1.0, 0.0, 1.0)
        );
        assert_eq!(filter_hit(Some(Action::Plan(1)), true), None);
        assert_eq!(
            filter_hit(Some(Action::Settings), true),
            Some(Action::Settings)
        );
        assert_eq!(
            filter_hit(Some(Action::Plan(1)), false),
            Some(Action::Plan(1))
        );
    }

    #[test]
    fn status_menu_cross_anchor_glide_and_140ms_close_fade_converge() {
        let mut glide = glide_motion(1120, 1000, 1.5);
        assert!((glide.x - 80.0).abs() < 1e-9);
        assert!((glide.opacity - 1.0).abs() < 1e-9 && (glide.scale_x - 1.0).abs() < 1e-9);
        assert!(!step_menu_surface(&mut glide, 0.016, false));
        assert!(glide.x < 80.0 && glide.x > 0.0);
        assert!((glide_motion(2000, 1000, 1.0).x - MAX_GLIDE_OFFSET_DIP).abs() < 1e-9);
        let mut pose = initial_motion(true);
        let fade = CloseFade::start(pose, 100.0);
        assert!(!fade.step(&mut pose, 170.0));
        assert!(pose.opacity > 0.0 && pose.opacity < 1.0);
        assert!((pose.scale_x - 1.0).abs() < 1e-9 && (pose.scale_y - 1.0).abs() < 1e-9);
        assert!(fade.step(&mut pose, 240.0));
        assert!(pose.opacity.abs() < 1e-9);
        assert!((pose.scale_x - 1.0).abs() < 1e-9 && (pose.scale_y - 1.0).abs() < 1e-9);
        let bounds = RECT {
            left: 200,
            top: 80,
            right: 474,
            bottom: 300,
        };
        let pos = close_pos(bounds, 1.5);
        assert_eq!(
            (pos.x, pos.y),
            (200 - round(LEFT * 1.5), 80 - round(TOP * 1.5))
        );
    }

    #[test]
    fn opening_handoff_preserves_live_pose_and_velocities() {
        let mut live = entrance();
        (live.scale_x, live.scale_y, live.opacity, live.y) = (0.95, 0.97, 0.42, -2.2);
        (
            live.scale_x_velocity,
            live.opacity_velocity,
            live.y_velocity,
        ) = (1.4, 9.5, 32.0);
        let bounds = RECT {
            left: 100,
            top: 60,
            right: 290,
            bottom: 157,
        };
        let img = image::RgbaImage::from_pixel(160, 120, image::Rgba([0, 0, 0, 255]));
        let handoff = capture_handoff((&img, None), (bounds, 1.0), live, [12.0, -4.0, 8.0, 16.0]);
        let (seeded, pending) = opening_handoff(Some(handoff), false);
        assert!(pending.is_some());
        assert!((seeded.scale_x - 0.95).abs() < 1e-9 && (seeded.opacity - 0.42).abs() < 1e-9);
        assert!((seeded.scale_x_velocity - 1.4).abs() < 1e-9);
        assert!((seeded.opacity_velocity - 9.5).abs() < 1e-9);
        assert!((seeded.y_velocity - 32.0).abs() < 1e-9);
        let mut raw_null = ptr::null_mut();
        assert!(OutgoingWindow::take(&mut raw_null).is_none());
    }
}

pub(super) fn fit_panel(
    pos: &mut POINT,
    work: RECT,
    (sx, sy): (f64, f64),
    (width, height): (f64, f64),
) -> RECT {
    let left = round(LEFT * sx);
    let top = round(TOP * sy);
    let right = round((LEFT + width) * sx);
    let bottom = round((TOP + height) * sy);
    pos.x = pos.x.min(work.right - right).max(work.left - left);
    pos.y = pos.y.min(work.bottom - bottom).max(work.top - top);
    RECT {
        left: pos.x + left,
        top: pos.y + top,
        right: pos.x + right,
        bottom: pos.y + bottom,
    }
}

pub(super) fn work_area(point: POINT) -> Result<RECT> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>())?,
        ..Default::default()
    };
    // SAFETY: nearest monitor is queried synchronously into a sized stack buffer.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &raw mut info) == 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(info.rcWork)
}

impl Drop for Popup {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: The owning UI thread tears down its popup while its window state is still live.
            unsafe {
                if IsWindow(self.hwnd) != 0 {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }
}

impl Popup {
    fn seed_handoff(
        &mut self,
        (frame, scale): (&Frame, f64),
        (reduced, blur): (bool, bool),
        (offset, work, now): (f64, RECT, f64),
    ) -> bool {
        let Some(handoff) = self.handoff.take() else {
            return false;
        };
        let mut target = power_pos(frame, offset, initial_motion(true), scale);
        let rect = fit_panel(&mut target, work, (scale, scale), (WIDTH, self.view.height));
        let ctx = switch_context(rect, (scale, now), (blur, reduced));
        self.morph.start(&handoff, ctx);
        self.motion = if reduced {
            initial_motion(true)
        } else {
            handoff.pose
        };
        self.last = now;
        self.settled = reduced;
        true
    }

    fn present(
        &mut self,
        frame: &Frame,
        (offset, work): (f64, RECT),
        (scale, bounds): (f64, &mut Option<RECT>),
        redraw: bool,
    ) -> Result<()> {
        let target = (WIDTH, self.view.height);
        self.morph.retarget_size(target);
        let mut pose = self.motion;
        let (dx, dy) = self.morph.offset();
        pose.x += dx;
        pose.y += dy;
        let size = self.morph.current_size(target);
        let mut pos = power_pos(frame, offset, pose, scale);
        let panel = fit_panel(
            &mut pos,
            work,
            (scale * pose.scale_x, scale * pose.scale_y),
            size,
        );
        let first = self.surface.is_none();
        let panel = if self.glass.enabled() {
            self.glass.present(
                (self.hwnd, &mut self.surface),
                (&self.view.image, redraw),
                (panel, (LEFT, TOP)),
            )?
        } else {
            let composed = self.morph.compose(&self.view.image, target, scale);
            let source = composed.unwrap_or(&self.view.image);
            upload(&mut self.surface, source, pose, scale)?;
            let surface = self.surface.as_ref().ok_or("Missing power surface")?;
            surface.show_at(self.hwnd, pos, crate::render::byte(255.0 * pose.opacity))?;
            panel
        };
        self.last_bounds = Some(panel);
        *bounds = Some(panel);
        if first {
            show(self.hwnd);
            self.outgoing = None;
        }
        Ok(())
    }

    fn new(
        hwnd: HWND,
        view: View,
        (motion, handoff, last, settled): (
            MenuSurfaceMotionState,
            Option<StatusMenuHandoff>,
            f64,
            bool,
        ),
        outgoing: Option<OutgoingWindow>,
    ) -> Self {
        Self {
            hwnd,
            menu: Menu::default(),
            view,
            surface: None,
            worker: None,
            pressed: None,
            grip: None,
            scroll_target: 0.0,
            last_battery: None,
            motion,
            handoff,
            outgoing,
            morph: StatusMenuMorph::default(),
            glass: Default::default(),
            closing: None,
            last_bounds: None,
            last,
            settled,
            dirty: true,
            tracking_leave: false,
        }
    }

    fn detach_hwnd(&mut self) -> Option<OutgoingWindow> {
        if self.closing.is_some() {
            return None;
        }
        end_drag(self.hwnd, &mut self.grip);
        OutgoingWindow::take(&mut self.hwnd)
    }

    pub(super) fn open(&self) -> bool {
        self.closing.is_none()
    }

    pub(super) fn anchor(&self) -> Option<POINT> {
        self.closing
            .is_none()
            .then_some(self.last_bounds?)
            .map(|r| POINT {
                x: r.left,
                y: r.top,
            })
    }

    pub(super) fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        let bounds = self.closing.is_none().then_some(self.last_bounds?)?;
        Some(capture_handoff(
            self.glass
                .handoff_controls(self.morph.presented(&self.view.image)),
            (bounds, scale),
            self.motion,
            self.morph.velocity(),
        ))
    }

    pub fn moving(&self) -> bool {
        self.closing.is_some()
            || !self.settled
            || self.morph.moving()
            || self.glass.moving()
            || self.worker.is_some()
    }

    fn begin_close(&mut self, now: f64) -> bool {
        if self.last_bounds.is_none() {
            return false;
        }
        if self.closing.is_none() {
            self.closing = Some(CloseFade::start(self.motion, now));
            self.worker = None;
            end_drag(self.hwnd, &mut self.grip);
            self.pressed = None;
            self.view.set_pressed(None);
        }
        true
    }

    fn advance(&mut self, now: f64, reduced: bool) {
        let dt_sec = if self.settled && !self.morph.moving() {
            0.0
        } else {
            (now - self.last) / 1000.0
        };
        self.last = now;
        let (offset, scroll_done) =
            smooth_wheel_step(self.menu.offset, self.scroll_target, dt_sec, reduced);
        self.menu.offset = offset;
        let position_done = step_menu_surface(&mut self.motion, dt_sec / 1.75, reduced);
        let size_done = self.view.advance(dt_sec / 1.75, reduced);
        let morph_done = self.morph.advance(dt_sec, reduced);
        self.settled = position_done && size_done && morph_done && scroll_done;
    }

    fn load_plans(&mut self) {
        match query(None) {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => {
                crate::media::report(format_args!("Load power plans: {error}"));
                self.menu.snapshot.failed = true;
            }
        }
    }

    fn sync_battery(&mut self, reading: Option<&BatterySnapshot>, probe: bool) {
        let key = battery_key(reading);
        if self.last_battery != key {
            let was_wireless = self.last_battery.as_ref().is_some_and(|k| !k.0.is_empty());
            let wireless = key.as_ref().is_some_and(|k| !k.0.is_empty());
            if wireless != was_wireless {
                self.menu.focus = None;
                self.pressed = None;
                self.view.set_pressed(None);
                end_drag(self.hwnd, &mut self.grip);
                if !wireless && !probe && self.worker.is_none() {
                    self.load_plans();
                }
            }
            self.last_battery = key;
            self.dirty = true;
        }
    }

    fn apply_wheel(
        &mut self,
        delta: i32,
        point: Option<(f64, f64)>,
        (now, reduced): (f64, bool),
    ) -> (bool, bool) {
        let in_view = self
            .view
            .scrollbar
            .zip(point)
            .is_some_and(|(bar, (_, y))| bar.in_viewport(y));
        if delta == 0 || self.grip.is_some() || !in_view {
            return (false, false);
        }
        let visual = self.pressed.take().is_some()
            | self.view.set_highlight_latch(false)
            | self.menu.focus.take().is_some();
        self.view.set_pressed(None);
        self.view.select(None, false);
        self.scroll_target = (self.scroll_target - f64::from(delta) * 36.0 / 120.0)
            .clamp(0.0, self.menu.max_scroll());
        let moving = (self.menu.offset - self.scroll_target).abs() > 1e-6;
        if reduced {
            if moving {
                self.menu.set_scroll(self.scroll_target);
            }
            let dirty = moving || visual;
            self.dirty |= dirty;
            return (dirty, false);
        }
        if moving && self.settled {
            self.last = now;
            self.settled = false;
        }
        self.dirty |= visual;
        (visual, !visual && moving)
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else { return };
        match worker.try_recv() {
            Ok(snapshot) => self.menu.update(snapshot),
            Err(TryRecvError::Empty) => return,
            Err(error) => {
                crate::media::report(format_args!("Power menu: {error}"));
                self.menu.pending = false;
                self.menu.snapshot.failed = true;
            }
        }
        self.scroll_target = self.scroll_target.min(self.menu.max_scroll());
        end_drag(self.hwnd, &mut self.grip);
        if self.pressed != Some(Action::Settings) {
            self.pressed = None;
            self.view.set_pressed(None);
        }
        self.view.select(self.menu.focus, false);
        self.worker = None;
        self.dirty = true;
    }
}

fn power_pos(frame: &Frame, offset: f64, pose: MenuSurfaceMotionState, scale: f64) -> POINT {
    let area = HIT_AREA.get();
    let usage = f64::from(frame.page == NotchView::AiUsage);
    let anchor = 71.0 + frame.battery.extra() / 2.0;
    POINT {
        x: area.right
            - round(
                (offset + usage - frame.controls.dx[1] + (anchor + LEFT) * pose.scale_x - pose.x)
                    * scale,
            ),
        y: area.top + round((40.0 + frame.status_y + usage + pose.y - TOP * pose.scale_y) * scale),
    }
}

pub(super) struct MenuFrame<'a> {
    pub(super) frame: &'a Frame,
    pub(super) offset: f64,
    pub(super) now: f64,
    pub(super) center: POINT,
    pub(super) scale: f64,
    pub(super) locale: &'a vnotch_core::i18n::LocaleService,
    pub(super) settings: &'a super::NotchSettings,
    pub(super) live: bool,
    pub(super) reduced: bool,
}

impl MenuFrame<'_> {
    pub(super) fn button(&self, menu: StatusMenu) -> crate::canvas::Rect {
        let area = HIT_AREA.get();
        let id = menu as usize;
        let frame = self.frame;
        let usage = f64::from(frame.page == NotchView::AiUsage);
        let dx = frame.controls.dx[id] + frame.controls.pull[id].0;
        let dy = if id == 2 {
            frame.network_y
        } else {
            frame.status_y
        };
        let extra = if id == 1 { frame.battery.extra() } else { 0. };
        let x =
            f64::from(area.right) / self.scale - self.offset + usage * (frame.usage_x - 1.) + dx;
        let y = f64::from(area.top) / self.scale + dy + usage + frame.controls.pull[id].1;
        let width = crate::control_center::width(id) + extra;
        [x - width * 0.5, y, width, 28.]
    }
}

impl Surface {
    pub(super) fn menu_frame<'a>(
        &'a self,
        (frame, offset, now): (&'a Frame, f64, f64),
        center: POINT,
        (settings, reduced): (&'a super::NotchSettings, bool),
    ) -> MenuFrame<'a> {
        MenuFrame {
            frame,
            offset,
            now,
            center,
            scale: self.scale,
            locale: &self.renderer.locale,
            live: self.renderer.live_glass(),
            settings,
            reduced,
        }
    }
}

impl Popup {
    fn update_and_present(
        &mut self,
        (context, work): (&MenuFrame<'_>, RECT),
        (battery, probe): (&crate::battery::Indicator, bool),
        bounds: &mut Option<RECT>,
    ) -> Result<()> {
        let now = context.now;
        let reading = battery.reading();
        let changed = self.glass.sync(
            (self.hwnd, context.scale, now),
            (context.settings, context.reduced, context.live),
            context.button(StatusMenu::Power),
            &mut self.handoff,
        )?;
        if changed {
            self.morph = StatusMenuMorph::default();
            self.motion = initial_motion(true);
            self.dirty = true;
        }
        self.poll();
        self.sync_battery(reading, probe);
        let redraw = self.dirty
            || battery.animating(now)
            || self.view.animating()
            || (self.menu.offset - self.scroll_target).abs() > f64::EPSILON;
        if !self.glass.enabled()
            && self.settled
            && !redraw
            && self.handoff.is_none()
            && !self.morph.moving()
        {
            return Ok(());
        }
        self.advance(now, context.reduced);
        self.view
            .set_morphing(self.glass.enabled() || self.morph.moving());
        if redraw {
            let _overlay = self
                .glass
                .enabled()
                .then(crate::canvas::GlassOverlay::begin);
            let accent = &context.settings.accent_color;
            self.view
                .draw(&self.menu, reading, context.locale, accent)?;
            self.dirty = false;
        }
        let _ = self.seed_handoff(
            (context.frame, context.scale),
            (context.reduced, context.settings.enable_blur_effects),
            (context.offset, work, now),
        );
        self.settled &= !self.view.animating() && !self.morph.moving();
        self.present(
            context.frame,
            (context.offset, work),
            (context.scale, bounds),
            redraw,
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum StatusMenu {
    Bluetooth = 0,
    Power = 1,
    Network = 2,
    Display = 3,
}

impl StatusMenu {
    pub(super) const CLOSE_ORDER: [Self; 4] =
        [Self::Bluetooth, Self::Display, Self::Power, Self::Network];

    fn open(self, status: &super::StatusSessions, power: Option<&Popup>) -> bool {
        match self {
            Self::Bluetooth => status.bluetooth.open(),
            Self::Power => power.is_some_and(Popup::open),
            Self::Network => status.network.open(),
            Self::Display => status.display.open(),
        }
    }

    pub(super) fn close(self, host: &mut StatusMenus<'_>) {
        match self {
            Self::Bluetooth => {
                if host.status.bluetooth.close() {
                    host.clicks.popup = None;
                }
            }
            Self::Power => {
                if host.power.take().is_some() {
                    host.clicks.popup = None;
                }
            }
            Self::Network => host.status.network.close(host.desktop_layer, host.clicks),
            Self::Display => {
                host.status
                    .display
                    .close(host.desktop_layer, host.clicks, host.tooltip);
            }
        }
    }

    pub(super) fn dismiss(self, host: &mut StatusMenus<'_>, now: f64) {
        if self.open(host.status, host.power.as_ref()) {
            if matches!(self, Self::Display) {
                host.hide_brightness_tooltip();
            }
            host.hover.status_menu_closed(host.view, now);
        }
        let instant = host.probe || host.reduced_motion;
        let started = match self {
            Self::Bluetooth => host.status.bluetooth.begin_close(now, instant),
            Self::Power => {
                !instant
                    && host
                        .power
                        .as_mut()
                        .is_some_and(|popup| popup.begin_close(now))
            }
            Self::Network => host
                .status
                .network
                .begin_close(now, instant, host.desktop_layer),
            Self::Display => host
                .status
                .display
                .begin_close(now, instant, host.desktop_layer),
        };
        if started {
            host.clicks.popup = None;
            if matches!(self, Self::Network) {
                host.clicks.submenu = None;
            }
        } else {
            self.close(host);
        }
    }

    pub(super) fn presentation_offset(
        self,
        host: &mut StatusMenus<'_>,
        frame: &Frame,
        now: f64,
    ) -> Option<f64> {
        let offsets = crate::settings_editor::control_offsets(&host.view.settings);
        let offset = frame.battery.offset(&offsets, self as usize);
        if offset.is_none() || host.visibility.hidden() || host.view.controls.dragging() {
            self.close(host);
            return None;
        }
        if host.view.target() == NotchView::Compact || host.view.running() {
            self.dismiss(host, now);
            return None;
        }
        offset
    }

    fn active_anchor(host: &StatusMenus<'_>) -> Option<POINT> {
        host.status
            .bluetooth
            .anchor()
            .or_else(|| host.power.as_ref().and_then(Popup::anchor))
            .or_else(|| host.status.network.anchor())
            .or_else(|| host.status.display.anchor())
    }

    pub(super) fn escape(self, host: &mut StatusMenus<'_>, now: f64) {
        host.dismiss_status_menus(now);
        *host.keyboard_focus = Some(super::FocusItem::Control(self as usize));
        // SAFETY: Return keyboard focus to the owning window while the popup fades out.
        unsafe {
            SetFocus(host.hwnd);
        }
    }

    pub(super) fn begin_switch(
        self,
        host: &mut StatusMenus<'_>,
    ) -> (Option<StatusMenuHandoff>, Option<OutgoingWindow>) {
        let source =
            Self::active_anchor(host).and_then(|_| Self::active(host.status, host.power.as_ref()));
        let handoff = source.and_then(|menu| menu.capture(host, self));
        let outgoing = if handoff.is_some() {
            source.and_then(|menu| menu.detach(host))
        } else {
            None
        };
        host.close_status_menus();
        host.hover.cancel();
        (handoff, outgoing)
    }

    pub(super) fn active(status: &super::StatusSessions, power: Option<&Popup>) -> Option<Self> {
        [Self::Bluetooth, Self::Power, Self::Network, Self::Display]
            .into_iter()
            .find(|menu| menu.open(status, power))
    }

    fn capture(self, host: &StatusMenus<'_>, destination: Self) -> Option<StatusMenuHandoff> {
        let scale = host.surface.scale;
        let mut handoff = match self {
            Self::Bluetooth => host.status.bluetooth.capture_handoff(scale)?,
            Self::Power => host.power.as_ref()?.capture_handoff(scale)?,
            Self::Network => host.status.network.capture_handoff(scale)?,
            Self::Display => host.status.display.capture_handoff(scale)?,
        };
        let offsets = crate::settings_editor::control_offsets(&host.view.settings);
        handoff.forward = offsets[destination as usize]? <= offsets[self as usize]?;
        Some(handoff)
    }

    fn detach(self, host: &mut StatusMenus<'_>) -> Option<OutgoingWindow> {
        match self {
            Self::Bluetooth => host.status.bluetooth.detach_hwnd(),
            Self::Power => host.power.as_mut()?.detach_hwnd(),
            Self::Network => host.status.network.detach_hwnd(),
            Self::Display => host.status.display.detach_hwnd(),
        }
    }
}

impl StatusMenus<'_> {
    pub(super) fn toggle_power(&mut self, now: f64) -> Result<()> {
        if StatusMenu::Power.open(self.status, self.power.as_ref()) {
            StatusMenu::Power.dismiss(self, now);
            return Ok(());
        }
        let (handoff, outgoing) = StatusMenu::Power.begin_switch(self);
        let view = View::new(self.surface.renderer.dpi)?;
        let wireless = self
            .view
            .battery
            .reading()
            .is_some_and(|v| !v.device_id.is_empty());
        let hwnd = create(
            self.hwnd,
            self.center,
            w!("VNotchNativePower"),
            w!("V-Notch Power"),
        )?;
        let (motion, pending) = opening_handoff(handoff, self.reduced_motion);
        let mut popup = Popup::new(
            hwnd,
            view,
            (motion, pending, now, self.reduced_motion),
            outgoing,
        );
        if !wireless && !self.probe {
            popup.load_plans();
        }
        *self.power = Some(popup);
        super::apply_visibility(hwnd, self.view.settings.invisible_mode);
        Ok(())
    }

    pub(super) fn paint_power(&mut self, frame: &Frame, now: f64) -> Result<()> {
        let Some(popup) = self.power.as_mut() else {
            return Ok(());
        };
        if let Some(fade) = popup.closing {
            let done = if popup.glass.enabled() {
                popup
                    .glass
                    .close((popup.hwnd, &mut popup.surface), &popup.view.image, now)?
            } else {
                fade.paint(
                    (&mut popup.motion, popup.last_bounds),
                    (popup.hwnd, &mut popup.surface),
                    ((&popup.morph, &popup.view.image), (now, self.surface.scale)),
                )?
            };
            if done {
                StatusMenu::Power.close(self);
            }
            return Ok(());
        }
        let Some(offset) = StatusMenu::Power.presentation_offset(self, frame, now) else {
            return Ok(());
        };
        let context = self.surface.menu_frame(
            (frame, offset, now),
            self.center,
            (&self.view.settings, self.reduced_motion),
        );

        let work = work_area(context.center)?;
        let Some(popup) = self.power.as_mut() else {
            return Ok(());
        };
        popup.update_and_present(
            (&context, work),
            (&self.view.battery, self.probe),
            &mut self.clicks.popup,
        )
    }

    fn power_wheel(&mut self, msg: &MSG, now: f64) -> bool {
        let reduced = self.reduced_motion || self.probe;
        let scale = self.surface.scale;
        let (redraw, schedule) = {
            let Some(popup) = self.power.as_mut() else {
                return false;
            };
            let delta = super::coalesce_wheel_delta(popup.hwnd, msg);
            let point = wheel_point(popup.last_bounds, msg.pt, scale, popup.motion);
            popup.apply_wheel(delta, point, (now, reduced))
        };
        if schedule {
            self.needs_schedule = true;
        }
        redraw
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Route native input and handle the selected action in a single dispatch table"
    )]
    pub(super) fn power_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let Some(popup) = self.power.as_mut() else {
            return Ok(false);
        };
        if popup.closing.is_some() {
            if !is_status_input(msg.message) {
                super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
            }
            return Ok(false);
        }
        if repeat_activation(msg) {
            return Ok(false);
        }
        let [a, b, c, d, ..] = msg.lParam.to_le_bytes();
        let point = (
            f64::from(i16::from_le_bytes([a, b])) / self.surface.scale / popup.motion.scale_x,
            f64::from(i16::from_le_bytes([c, d])) / self.surface.scale / popup.motion.scale_y,
        );
        let bar = popup
            .view
            .scrollbar
            .filter(|_| popup.grip.is_some() || point.1 < TOP + popup.view.height);
        if msg.message == super::RELEASE {
            // SAFETY: A new gesture may have acquired capture since the message was queued.
            if unsafe { GetCapture() } != popup.hwnd {
                popup.grip = None;
            }
            return Ok(false);
        }
        if matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE)
            && let Some(offset) = scroll_pointer(
                popup.hwnd,
                &mut popup.grip,
                (bar, popup.menu.offset),
                (msg.message, point),
            )
        {
            popup.menu.set_scroll(offset);
            popup.scroll_target = popup.menu.offset;
            popup.pressed = None;
            popup.view.set_pressed(None);
            popup.view.select(None, true);
            popup.dirty = true;
            set_cursor(popup.hwnd, CursorKind::Hand);
            return Ok(true);
        }
        let hit = filter_hit(popup.view.hit(point), popup.menu.pending);
        let mut request = None;
        match msg.message {
            WM_CLOSE => {
                StatusMenu::Power.dismiss(self, now);
                return Ok(true);
            }
            WM_MOUSEMOVE => {
                if !popup.tracking_leave {
                    super::WindowInput::track_window_leave(popup.hwnd)?;
                    popup.tracking_leave = true;
                }
                set_cursor(
                    popup.hwnd,
                    if hit.is_some() || bar.is_some_and(|b| b.contains(point)) {
                        CursorKind::Hand
                    } else {
                        CursorKind::Arrow
                    },
                );
                let inside = in_menu_surface(point, (WIDTH, popup.view.height));
                let latch_changed = popup.view.set_highlight_latch(inside && hit.is_none());
                if popup.menu.focus == hit && !latch_changed && !popup.view.drag_button(point) {
                    return Ok(false);
                }
                popup.menu.focus = hit;
                popup
                    .view
                    .set_pressed(popup.pressed.filter(|a| Some(*a) == hit));
            }
            super::WM_MOUSELEAVE => {
                popup.tracking_leave = false;
                set_cursor(popup.hwnd, CursorKind::Arrow);
                let _ = popup.view.set_highlight_latch(false);
                popup.menu.focus = None;
                popup.pressed = None;
                popup.view.set_pressed(None);
            }
            WM_MOUSEWHEEL => return Ok(self.power_wheel(msg, now)),
            WM_LBUTTONDOWN => {
                let _ = popup.view.set_highlight_latch(false);
                popup.menu.focus = hit;
                popup.pressed = hit;
                popup.view.set_pressed(hit);
                popup.view.drag_button(point);
            }
            WM_LBUTTONUP => {
                popup.view.set_pressed(None);
                if popup.pressed.take() == hit {
                    request = hit;
                }
            }
            WM_KEYDOWN => {
                let _ = popup.view.set_highlight_latch(false);
                let key = u16::try_from(msg.wParam)?;
                match key {
                    VK_ESCAPE => {
                        StatusMenu::Power.escape(self, now);
                        return Ok(true);
                    }
                    VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                        if popup
                            .last_battery
                            .as_ref()
                            .is_none_or(|key| key.0.is_empty())
                        {
                            popup.menu.navigate_plans((
                                matches!(key, VK_END | VK_NEXT),
                                matches!(key, VK_HOME | VK_END),
                            ));
                        }
                    }
                    VK_UP => popup.view.navigate(&mut popup.menu, true),
                    VK_DOWN | VK_TAB => {
                        popup
                            .view
                            .navigate(&mut popup.menu, key == VK_TAB && shift_down());
                    }
                    VK_RETURN | VK_SPACE => {
                        request = filter_hit(popup.view.selection(&popup.menu), popup.menu.pending);
                    }
                    _ => return Ok(false),
                }
                popup.scroll_target = popup.menu.offset;
            }
            _ => {
                super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
                return Ok(false);
            }
        }
        popup
            .view
            .select(popup.menu.focus, msg.message == WM_KEYDOWN);
        popup.dirty = true;
        if !self.probe {
            match request {
                Some(Action::Plan(id))
                    if popup.worker.is_none() && popup.menu.snapshot.can_activate(id) =>
                {
                    crate::sounds::play(&self.view.settings, InteractionCue::Select);
                    match query(Some(id)) {
                        Ok(worker) => {
                            popup.worker = Some(worker);
                            popup.menu.pending = true;
                            popup.menu.focus = None;
                            let _ = popup.view.set_highlight_latch(false);
                            popup.view.select(None, false);
                        }
                        Err(error) => {
                            crate::media::report(format_args!("Power plan worker: {error}"));
                            popup.menu.snapshot.failed = true;
                        }
                    }
                }
                Some(Action::Settings) => {
                    crate::sounds::play(&self.view.settings, InteractionCue::Menu);
                    StatusMenu::Power.dismiss(self, now);
                    // SAFETY: both arguments are static and the system owns the settings handler.
                    let result = unsafe {
                        windows_sys::Win32::UI::Shell::ShellExecuteW(
                            self.hwnd,
                            w!("open"),
                            w!("ms-settings:batterysaver"),
                            ptr::null(),
                            ptr::null(),
                            SW_SHOWNORMAL,
                        )
                    };
                    if result as isize <= 32 {
                        crate::media::report(format_args!(
                            "Power settings launch failed: {}",
                            result as isize
                        ));
                    }
                }
                _ => {}
            }
        }
        Ok(true)
    }
}
pub(super) fn create(
    owner: HWND,
    center: POINT,
    class_name: *const u16,
    title: *const u16,
) -> Result<HWND> {
    create_with_proc(owner, center, (class_name, title), Some(status_popup_proc))
}

pub(super) fn create_with_proc(
    owner: HWND,
    center: POINT,
    (class_name, title): (*const u16, *const u16),
    procedure: windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC,
) -> Result<HWND> {
    // SAFETY: All callers provide a static name and procedure. The UI
    // thread routes input before dispatch.
    let hwnd = unsafe {
        let class = WNDCLASSW {
            hInstance: super::GetModuleHandleW(ptr::null()),
            lpfnWndProc: procedure,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: class_name,
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0
            && io::Error::last_os_error().raw_os_error() != Some(1410)
        {
            return Err(io::Error::last_os_error().into());
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            title,
            WS_POPUP,
            center.x,
            center.y,
            1,
            1,
            owner,
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    crate::shell_icon_cache::apply_window_icon(hwnd.cast());
    Ok(hwnd)
}

pub(super) fn show(hwnd: HWND) {
    // SAFETY: the window now has a valid layered bitmap and belongs to this thread.
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

pub(super) fn upload(
    buffer: &mut Option<Surface<()>>,
    source: &image::RgbaImage,
    motion: MenuSurfaceMotionState,
    scale: f64,
) -> Result<bool> {
    let first = buffer.is_none();
    let width = round(f64::from(source.width()) * motion.scale_x).max(1);
    let height = round(f64::from(source.height()) * motion.scale_y).max(1);
    if buffer
        .as_ref()
        .is_none_or(|s| width > s.size.cx || height > s.size.cy || (s.scale - scale).abs() > 1e-6)
    {
        let size = SIZE {
            cx: width.max(i32::try_from(source.width())?),
            cy: height.max(i32::try_from(source.height())?),
        };
        let dpi = u32::try_from(round(scale * 96.0))?;
        *buffer = Some(Surface::allocate_surface((), size, dpi)?);
    }
    let surface = buffer.as_mut().ok_or("Missing menu surface")?;
    let resized =
        (source.dimensions() != (width.cast_unsigned(), height.cast_unsigned())).then(|| {
            image::imageops::resize(
                source,
                width.cast_unsigned(),
                height.cast_unsigned(),
                image::imageops::FilterType::Triangle,
            )
        });
    let image = resized.as_ref().unwrap_or(source);
    surface.reset_composition();
    surface.upload_subrect(image)?;
    Ok(first)
}

pub(super) fn shift_down() -> bool {
    // SAFETY: Thread-local key state query takes a constant virtual-key code and no pointers.
    unsafe { GetKeyState(i32::from(VK_SHIFT)) < 0 }
}

pub(super) fn initial_motion(reduced: bool) -> MenuSurfaceMotionState {
    if reduced {
        MenuSurfaceMotionState {
            scale_x: 1.0,
            scale_y: 1.0,
            x: 0.0,
            y: 0.0,
            opacity: 1.0,
            scale_x_velocity: 0.0,
            scale_y_velocity: 0.0,
            x_velocity: 0.0,
            y_velocity: 0.0,
            opacity_velocity: 0.0,
        }
    } else {
        entrance()
    }
}

pub(super) fn entrance() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 0.92,
        scale_y: 0.948,
        x: 0.0,
        y: -4.0,
        opacity: 0.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}
