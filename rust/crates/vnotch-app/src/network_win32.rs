use super::{
    Frame, HIT_AREA, NotchView, Result, StatusMenus, Surface, clipboard_win32, power_win32 as panel,
};
use crate::media::report;
use crate::menu_motion::{
    SWITCH_BLUR, SWITCH_REDUCED, StatusMenuHandoff, StatusMenuMorph, SwitchContext,
    in_menu_surface, smooth_wheel_step,
};
use crate::network::{Action, Page, Snapshot};
use crate::network_view::{self, Menu, View};
use crate::network_worker::{Lookup, Update, Worker, icon};
use crate::power_view::{LEFT, TOP};
use std::time::{Duration, Instant};
use vnotch_core::audio::InteractionCue;
use vnotch_core::foundation::math::{MenuSurfaceMotionState, step_menu_surface};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even as round;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, IsWindow, MSG, SW_SHOWNOACTIVATE, ShowWindow, WM_CLOSE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};
use windows_sys::core::w;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equal_copy_values_keep_independent_feedback_deadlines() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut data = crate::network::sample();
        data.status.gateway.clone_from(&data.status.ipv4);
        let menu = Menu::new(Page::Details, &data, &locale, false);
        let mut panel = Panel::from_parts(
            std::ptr::null_mut(),
            View::new(96)?,
            menu,
            (panel::initial_motion(true), None, 0.0, true),
        );
        let action = Action::Copy(data.status.ipv4.clone());
        panel.menu.focus = Some(1);
        panel.feedback(&action, "debug.copied", 10.0);
        panel.menu.focus = Some(2);
        panel.feedback(&action, "debug.copied", 100.0);
        assert_eq!(panel.feedback.len(), 2);
        assert!(panel.expire_feedback(1110.0));
        assert_eq!(panel.feedback.len(), 1);
        assert_eq!(panel.feedback[0].index, 2);
        assert!(!panel.expire_feedback(1199.0));
        assert!(panel.expire_feedback(1200.0));
        Ok(())
    }

    #[test]
    fn pending_airplane_row_is_disabled_until_readback() {
        let data = crate::network::sample();
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &data, &locale, true);
        menu.focus = Some(0);
        menu.set_pending(&Action::Airplane(true));
        assert_eq!(menu.rows[0].detail, "...");
        assert!(menu.selected().is_none());
        assert!(!menu.rows[0].enabled());
        menu.update(data.rows(Page::Network, &locale, true));
        assert!(menu.rows[0].enabled());
    }

    #[test]
    fn refresh_keeps_identical_pressed_target_and_scroll_destination() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut data = crate::network::sample();
        data.status.wifi_networks.resize(20, Default::default());
        let menu = Menu::new(Page::Wifi, &data, &locale, true);
        let mut panel = Panel::from_parts(
            std::ptr::null_mut(),
            View::new(96)?,
            menu,
            (panel::initial_motion(true), None, 0.0, true),
        );
        panel.menu.focus = Some(1);
        panel.pressed = Some((1, panel.menu.rows[1].action.clone()));
        panel.scroll_target = 70.0;
        panel.update(&data, &locale, true);
        assert!(panel.pressed.is_some());
        assert_eq!(panel.scroll_target, 70.0);
        data.status.wifi_networks[1].profile_name = "replacement".into();
        panel.update(&data, &locale, true);
        assert!(panel.pressed.is_none());
        Ok(())
    }

    #[test]
    fn submenu_flips_to_the_left_on_a_negative_origin_monitor() {
        let root = RECT {
            left: -505,
            right: -112,
            top: 20,
            bottom: 615,
        };
        let work = RECT {
            left: -1920,
            right: 0,
            top: -120,
            bottom: 920,
        };
        let anchor = submenu_anchor(root, work, 1.25, (157.0, 278.0));
        assert_eq!(anchor.x, -859);
        assert_eq!(anchor.y, 209);
    }

    #[test]
    fn wifi_popup_starts_flush_with_the_parent_row_on_either_side() {
        let locale = LocaleService::new(&[]);
        let menu = Menu::new(Page::Network, &crate::network::sample(), &locale, true);
        let wifi = submenu_row_index(&menu, Page::Wifi).unwrap();
        let root = RECT {
            left: -500,
            top: 10,
            right: -200,
            bottom: 610,
        };
        for scale in [1., 1.25, 1.5] {
            let [left, top, width, _] = panel::rect_dips(root, scale);
            let row_center = top + menu.top(wifi) + menu.rows[wifi].height() * 0.5;
            for side in [SubmenuSide::Left, SubmenuSide::Right] {
                let [x, y, w, h] = submenu_button(root, scale, &menu, wifi, side);
                assert_eq!(w, h);
                assert_eq!(h, menu.rows[wifi].height());
                assert!((y + h * 0.5 - row_center).abs() < 0.001);
                let gap = match side {
                    SubmenuSide::Left => x - left,
                    SubmenuSide::Right => left + width - x - w,
                };
                assert!(gap.abs() < 0.001);
            }
        }
    }

    #[test]
    fn submenu_row_index_falls_back_when_root_focus_is_cleared() {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &crate::network::sample(), &locale, true);
        let wifi = submenu_row_index(&menu, Page::Wifi).unwrap();
        assert_eq!(menu.rows[wifi].action, Action::Open(Page::Wifi));
        menu.focus = Some(0);
        assert_eq!(submenu_row_index(&menu, Page::Wifi), Some(wifi));
        menu.focus = Some(wifi);
        assert_eq!(submenu_row_index(&menu, Page::Wifi), Some(wifi));
    }

    #[test]
    fn submenu_horizontal_spring_seeds_side_offset_and_close_fade_converges() {
        let right = submenu_motion(SubmenuSide::Right, 0.2, false);
        assert!((right.scale_x - 0.95).abs() < 1e-9);
        assert!((right.scale_y - 0.9675).abs() < 1e-9);
        assert!((right.x - (-6.0)).abs() < 1e-9 && (right.y - (-4.0)).abs() < 1e-9);
        assert!(right.opacity.abs() < 1e-9);
        let left_up = submenu_motion(SubmenuSide::Left, 0.75, false);
        assert!((left_up.x - 6.0).abs() < 1e-9 && (left_up.y - 4.0).abs() < 1e-9);
        let snapped = submenu_motion(SubmenuSide::Right, 0.2, true);
        assert!((snapped.scale_x - 1.0).abs() < 1e-9 && snapped.x.abs() < 1e-9);
        assert!((snapped.opacity - 1.0).abs() < 1e-9);
        let mut pose = panel::initial_motion(true);
        let close = SubmenuClose::start(pose, (1.0, 0.8), 10.0);
        assert!(!close.step(&mut pose, 85.0));
        assert!(pose.opacity > 0.0 && pose.opacity < 1.0);
        assert!(pose.scale_x > 0.97 && pose.scale_x < 1.0);
        assert!(close.step(&mut pose, 160.0));
        assert!(pose.opacity.abs() < 1e-9);
        assert!((pose.scale_x - 0.97).abs() < 1e-9 && (pose.scale_y - 0.98).abs() < 1e-9);
        assert!((pose.x - 3.0).abs() < 1e-9 && (pose.y - 1.8).abs() < 1e-9);
    }

    #[test]
    fn submenu_origin_uses_left_right_edge_and_clamped_upward_y_slide() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 600,
        };
        let root_near_bottom = RECT {
            left: 700,
            top: 260,
            right: 1020,
            bottom: 580,
        };
        let (side, origin) =
            submenu_origin(root_near_bottom, work, 1.0, (240.0, 36.0, 240.0, 300.0));
        assert_eq!(side, SubmenuSide::Left);
        assert!((origin.0 - 1.0).abs() < 1e-9 && origin.1 > 0.5);
        let motion = submenu_motion(side, origin.1, false);
        assert!((motion.x - 6.0).abs() < 1e-9 && (motion.y - 4.0).abs() < 1e-9);
    }

    #[test]
    fn glass_submenu_switch_carries_visible_bounds_and_resets_row_input() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = crate::network::sample();
        let mut child = Panel::from_parts(
            std::ptr::null_mut(),
            View::new(96)?,
            Menu::new(Page::Details, &data, &locale, true),
            (panel::initial_motion(true), None, 0., true),
        );
        child.view.measure(&child.menu)?;
        child.last_bounds = Some(RECT {
            left: -100,
            top: 42,
            right: 120,
            bottom: 182,
        });
        child.pressed = Some((0, Action::PublicIp));
        child.scroll_target = 12.;
        child.switch_submenu(Menu::new(Page::Dns, &data, &locale, true), 1., 200., false)?;
        assert_eq!(child.menu.page, Page::Dns);
        assert_eq!(
            child.handoff.as_ref().unwrap().rect,
            [-100., 42., 220., 140.]
        );
        assert!(child.pressed.is_none());
        assert_eq!(child.scroll_target, 0.);
        assert!(child.dirty);
        child.switch_submenu(Menu::new(Page::Wifi, &data, &locale, true), 1., 220., true)?;
        assert!(child.handoff.is_none());
        Ok(())
    }

    #[test]
    fn adapter_animation_uses_its_own_deadline_until_the_last_close_frame() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = crate::network::sample();
        let make = |page| -> Result<Panel> {
            let mut panel = Panel::from_parts(
                std::ptr::null_mut(),
                View::new(96)?,
                Menu::new(page, &data, &locale, true),
                (panel::initial_motion(true), None, 0., true),
            );
            panel.last_bounds = Some(RECT::default());
            Ok(panel)
        };
        let mut child = make(Page::Adapters)?;
        child.settled = false;
        let mut session = Session {
            popup: Some(Popup {
                root: make(Page::Network)?,
                child: Some(child),
                pending_submenu: None,
                closing_children: Vec::new(),
                lookup: Lookup::new(0),
                latency: None,
                flags: 0,
                glass_layout: None,
                frame_due: None,
            }),
            ..Session::default()
        };
        let mut clock = super::super::frame_clock::FrameClock::new()?;
        let settings = super::super::NotchSettings {
            auto_animation_fps: true,
            ..Default::default()
        };
        clock.refresh = 120;
        let start = clock.begin_frame();
        session.schedule_frame(&clock, &settings);
        assert!(session.frame_deadline().is_none());
        assert!(session.moving());
        session.popup.as_mut().unwrap().glass_layout = Some(NetworkLayout::default());
        session.schedule_frame(&clock, &settings);
        let (_, due) = session.frame_deadline().unwrap();
        assert_eq!(due - start, clock.animation_period(&settings));
        assert!(!session.moving());
        let popup = session.popup.as_mut().unwrap();
        let layout = NetworkLayout {
            anchor: POINT { x: 123, y: 42 },
            ..Default::default()
        };
        assert!(popup.defer_frame(layout, start));
        assert_eq!(popup.glass_layout.unwrap().anchor.x, 123);
        assert!(!popup.defer_frame(layout, due));
        session.popup.as_mut().unwrap().retire_child(20., false);
        session.schedule_frame(&clock, &settings);
        assert_eq!(session.frame_deadline().unwrap().1, due);
        session.popup.as_mut().unwrap().closing_children.clear();
        session.schedule_frame(&clock, &settings);
        assert!(session.frame_deadline().is_none());
        assert!(!session.moving());
        Ok(())
    }

    #[test]
    fn retiring_multiple_submenus_keeps_concurrent_close_animations() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let data = crate::network::sample();
        let make = |page| -> Result<Panel> {
            let mut panel = Panel::from_parts(
                std::ptr::null_mut(),
                View::new(96)?,
                Menu::new(page, &data, &locale, true),
                (panel::initial_motion(true), None, 0.0, true),
            );
            panel.last_bounds = Some(RECT {
                left: 100,
                top: 100,
                right: 320,
                bottom: 240,
            });
            Ok(panel)
        };
        let mut popup = Popup {
            root: make(Page::Network)?,
            glass_layout: None,
            frame_due: None,
            child: Some(make(Page::Wifi)?),
            pending_submenu: None,
            closing_children: Vec::new(),
            lookup: Lookup::new(0),
            latency: None,
            flags: 0,
        };
        popup.retire_child(10.0, false);
        popup.child = Some(make(Page::Dns)?);
        popup.retire_child(30.0, false);
        assert_eq!(popup.closing_children.len(), 2);
        popup.root.menu.focus = submenu_row_index(&popup.root.menu, Page::Wifi);
        popup.pending_submenu = Some((Page::Wifi, 210.0));
        assert_eq!(popup.take_due_submenu(209.0), None);
        popup.root.menu.focus = None;
        assert_eq!(popup.take_due_submenu(210.0), None);
        popup.root.menu.focus = submenu_row_index(&popup.root.menu, Page::Wifi);
        popup.pending_submenu = Some((Page::Wifi, 390.0));
        assert_eq!(popup.take_due_submenu(390.0), Some(Page::Wifi));
        assert_eq!(popup.take_due_submenu(391.0), None);
        popup.child = Some(make(Page::Dns)?);
        popup.pending_submenu = Some((Page::Wifi, 393.));
        popup.refresh(&data, &locale, true, &[]);
        assert_eq!(popup.take_due_submenu(393.), Some(Page::Wifi));
        assert_eq!(popup.take_due_submenu(394.), None);
        Ok(())
    }
}

const SUBMENU_CLOSE_MS: f64 = 150.0;

#[derive(Clone, Copy, Debug)]
struct SubmenuClose {
    start: f64,
    origin: (f64, f64),
    from_opacity: f64,
    from_scale: (f64, f64),
    from_offset: (f64, f64),
}

impl SubmenuClose {
    fn start(pose: MenuSurfaceMotionState, origin: (f64, f64), now: f64) -> Self {
        Self {
            start: now,
            origin,
            from_opacity: pose.opacity.clamp(0.0, 1.0),
            from_scale: (pose.scale_x.max(0.5), pose.scale_y.max(0.5)),
            from_offset: (pose.x, pose.y),
        }
    }

    fn step(self, pose: &mut MenuSurfaceMotionState, now: f64) -> bool {
        let t = crate::motion::progress(now - self.start, SUBMENU_CLOSE_MS);
        let eased = crate::motion::spline(t, (0.23, 1.0), (0.32, 1.0));
        pose.opacity = (self.from_opacity * (1.0 - eased)).clamp(0.0, 1.0);
        pose.scale_x = crate::motion::mix(self.from_scale.0, 0.97, eased);
        pose.scale_y = crate::motion::mix(self.from_scale.1, 0.98, eased);
        pose.x = crate::motion::mix(self.from_offset.0, (self.origin.0 - 0.5) * 6.0, eased);
        pose.y = crate::motion::mix(self.from_offset.1, (self.origin.1 - 0.5) * 6.0, eased);
        t >= 1.0
    }
}

#[derive(Clone, Copy, Debug)]
enum PanelClose {
    Root(panel::CloseFade),
    Submenu(SubmenuClose),
}

struct RowFeedback {
    index: usize,
    action: Action,
    key: &'static str,
    until: f64,
}

struct Panel {
    hwnd: HWND,
    surface: Option<Surface<()>>,
    view: View,
    menu: Menu,
    motion: MenuSurfaceMotionState,
    handoff: Option<StatusMenuHandoff>,
    outgoing: Option<panel::OutgoingWindow>,
    morph: StatusMenuMorph,
    glass: super::glass_win32::MenuGlass,
    closing: Option<PanelClose>,
    submenu_origin: (f64, f64),
    rest_origin: Option<POINT>,
    last_bounds: Option<RECT>,
    last: f64,
    scroll_target: f64,
    bounds: RECT,
    dirty: bool,
    settled: bool,
    tracking_leave: bool,
    feedback: Vec<RowFeedback>,
    pressed: Option<(usize, Action)>,
    grip: Option<f64>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        panel::end_drag(self.hwnd, &mut self.grip);
        if !self.hwnd.is_null() {
            // SAFETY: Windows destroys owned windows when the UI thread closes the owner.
            unsafe {
                if IsWindow(self.hwnd) != 0 {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }
}

fn submenu_row_index(menu: &Menu, page: Page) -> Option<usize> {
    menu.focus
        .filter(|&i| {
            menu.rows
                .get(i)
                .is_some_and(|r| r.action == Action::Open(page))
        })
        .or_else(|| {
            menu.rows
                .iter()
                .position(|row| row.action == Action::Open(page))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmenuSide {
    Left,
    Right,
}

fn submenu_side(root: RECT, work: RECT, scale: f64, width: f64) -> SubmenuSide {
    let gap = round(5.0 * scale);
    let pixels = round(width * scale);
    let right = root.right + gap;
    let left = root.left - gap - pixels;
    if right + pixels > work.right && left >= work.left {
        SubmenuSide::Left
    } else {
        SubmenuSide::Right
    }
}

fn submenu_button(
    root: RECT,
    scale: f64,
    menu: &Menu,
    index: usize,
    side: SubmenuSide,
) -> crate::canvas::Rect {
    let [left, top, width, _] = panel::rect_dips(root, scale);
    let height = menu.rows[index].height();
    let size = height.min(width);
    let x = match side {
        SubmenuSide::Left => left,
        SubmenuSide::Right => left + width - size,
    };
    [x, top + menu.top(index) + (height - size) * 0.5, size, size]
}

fn submenu_anchor(root: RECT, work: RECT, scale: f64, (top, width): (f64, f64)) -> POINT {
    let gap = round(5.0 * scale);
    let pixels = round(width * scale);
    let x = match submenu_side(root, work, scale, width) {
        SubmenuSide::Right => root.right + gap,
        SubmenuSide::Left => root.left - gap - pixels,
    };
    POINT {
        x,
        y: root.top + round((top - 6.0) * scale),
    }
}

fn submenu_origin(
    root: RECT,
    work: RECT,
    scale: f64,
    (row_top, row_h, width, height): (f64, f64, f64, f64),
) -> (SubmenuSide, (f64, f64)) {
    let side = submenu_side(root, work, scale, width);
    let origin_x = if side == SubmenuSide::Left { 1.0 } else { 0.0 };
    let anchor = submenu_anchor(root, work, scale, (row_top, width));
    let mut pos = POINT {
        x: anchor.x - round(LEFT * scale),
        y: anchor.y - round(TOP * scale),
    };
    let clamped = panel::fit_panel(&mut pos, work, (scale, scale), (width, height));
    let row_cy = f64::from(root.top) + (row_top + row_h * 0.5) * scale;
    let height_px = f64::from((clamped.bottom - clamped.top).max(1));
    let anchor_y = ((row_cy - f64::from(clamped.top)) / height_px).clamp(0.0, 1.0);
    (side, (origin_x, anchor_y))
}

fn submenu_motion(side: SubmenuSide, anchor_y: f64, snap: bool) -> MenuSurfaceMotionState {
    if snap {
        return panel::initial_motion(true);
    }
    MenuSurfaceMotionState {
        scale_x: 0.95,
        scale_y: 0.9675,
        x: if side == SubmenuSide::Right {
            -6.0
        } else {
            6.0
        },
        y: if anchor_y > 0.5 { 4.0 } else { -4.0 },
        opacity: 0.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}

fn submenu_window_pos(
    base: POINT,
    (width, height): (f64, f64),
    origin: (f64, f64),
    (pose, scale): (MenuSurfaceMotionState, f64),
) -> POINT {
    let pivot_x = origin.0 * width;
    let pivot_y = origin.1 * height;
    POINT {
        x: base.x + round((pivot_x - (pivot_x + LEFT) * pose.scale_x + pose.x) * scale),
        y: base.y + round((pivot_y - (pivot_y + TOP) * pose.scale_y + pose.y) * scale),
    }
}

impl Panel {
    fn from_parts(
        hwnd: HWND,
        view: View,
        menu: Menu,
        (motion, handoff, last, settled): (
            MenuSurfaceMotionState,
            Option<StatusMenuHandoff>,
            f64,
            bool,
        ),
    ) -> Self {
        Self {
            hwnd,
            surface: None,
            menu,
            view,
            motion,
            handoff,
            outgoing: None,
            morph: StatusMenuMorph::default(),
            glass: Default::default(),
            closing: None,
            submenu_origin: (0.0, 0.0),
            rest_origin: None,
            last_bounds: None,
            last,
            scroll_target: 0.0,
            bounds: RECT::default(),
            dirty: true,
            settled,
            tracking_leave: false,
            feedback: Vec::new(),
            pressed: None,
            grip: None,
        }
    }

    fn new(
        preview: &StatusMenus<'_>,
        page: Page,
        now: f64,
        (handoff, outgoing): (Option<StatusMenuHandoff>, Option<panel::OutgoingWindow>),
    ) -> Result<Self> {
        let view = View::new(preview.surface.renderer.dpi)?;
        let menu = Menu::new(
            page,
            &preview.status.network.data,
            &preview.surface.renderer.locale,
            preview.view.settings.enable_local_only_mode,
        );
        let class = if page == Page::Network {
            w!("VNotchNativeNetwork")
        } else {
            w!("VNotchNativeNetworkSubmenu")
        };
        let hwnd = panel::create(preview.hwnd, preview.center, class, w!("V-Notch Network"))?;
        super::apply_visibility(hwnd, preview.view.settings.invisible_mode);
        let (motion, pending) = panel::opening_handoff(handoff, preview.reduced_motion);
        let mut panel = Self::from_parts(
            hwnd,
            view,
            menu,
            (motion, pending, now, preview.reduced_motion),
        );
        panel.outgoing = outgoing;
        Ok(panel)
    }

    fn new_submenu(
        preview: &StatusMenus<'_>,
        (page, now, snap): (Page, f64, bool),
        (root, work): (RECT, RECT),
        (row_top, row_h): (f64, f64),
    ) -> Result<Self> {
        let mut sub = Self::new(preview, page, now, (None, None))?;
        sub.view.measure(&sub.menu)?;
        let (side, origin) = submenu_origin(
            root,
            work,
            preview.surface.scale,
            (row_top, row_h, sub.view.width, sub.view.height),
        );
        sub.submenu_origin = origin;
        sub.motion = submenu_motion(side, origin.1, snap);
        sub.settled = snap;
        Ok(sub)
    }

    fn switch_submenu(&mut self, menu: Menu, scale: f64, now: f64, reduced: bool) -> Result<()> {
        let handoff = if reduced || self.handoff.is_some() {
            None
        } else {
            self.capture_handoff(scale)
        };
        self.view.switch_submenu(&menu)?;
        panel::end_drag(self.hwnd, &mut self.grip);
        if reduced || self.handoff.is_none() {
            self.handoff = handoff;
        }
        self.menu = menu;
        self.last = now;
        self.scroll_target = 0.;
        self.feedback.clear();
        self.pressed = None;
        self.dirty = true;
        self.settled = true;
        Ok(())
    }

    fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        let bounds = self.closing.is_none().then_some(self.last_bounds?)?;
        Some(panel::capture_handoff(
            self.glass
                .handoff_controls(self.morph.presented(&self.view.image)),
            (bounds, scale),
            self.motion,
            self.morph.velocity(),
        ))
    }

    fn scroll_moving(&self) -> bool {
        (self.scroll_target - self.menu.scroll_value()).abs() > 0.25
    }

    fn feedback(&mut self, action: &Action, key: &'static str, now: f64) {
        let index = self
            .menu
            .focus
            .filter(|_| self.menu.selected() == Some(action))
            .or_else(|| self.menu.rows.iter().position(|row| &row.action == action));
        if let Some(index) = index {
            self.feedback.retain(|item| item.index != index);
            self.feedback.push(RowFeedback {
                index,
                action: action.clone(),
                key,
                until: now + 1100.0,
            });
        }
    }

    fn expire_feedback(&mut self, now: f64) -> bool {
        let before = self.feedback.len();
        self.feedback.retain(|item| item.until > now);
        self.feedback.len() != before
    }

    fn update(&mut self, data: &Snapshot, locale: &LocaleService, local: bool) {
        let max = self.menu.max_scroll();
        self.menu.update(data.rows(self.menu.page, locale, local));
        self.feedback.retain(|item| {
            self.menu
                .rows
                .get(item.index)
                .is_some_and(|row| row.action == item.action)
        });
        self.scroll_target = self.scroll_target.min(self.menu.max_scroll());
        if (self.menu.max_scroll() - max).abs() > f64::EPSILON {
            panel::end_drag(self.hwnd, &mut self.grip);
        }
        if self.pressed.as_ref().is_some_and(|(index, action)| {
            self.menu
                .rows
                .get(*index)
                .is_none_or(|row| !row.enabled() || row.action != *action)
        }) {
            self.pressed = None;
            self.view.set_pressed(None);
        }
        self.dirty = true;
    }

    fn seed_handoff(
        &mut self,
        (anchor, work, scale): (POINT, RECT, f64),
        (now, flags): (f64, u8),
    ) -> bool {
        let Some(handoff) = self.handoff.take() else {
            return false;
        };
        let mut pos = POINT {
            x: anchor.x - round(LEFT * scale),
            y: anchor.y - round(TOP * scale),
        };
        let rect = panel::fit_panel(
            &mut pos,
            work,
            (scale, scale),
            (self.view.width, self.view.height),
        );
        let ctx = SwitchContext {
            target: panel::rect_dips(rect, scale),
            scale,
            now_ms: now,
            flags,
        };
        self.morph.start(&handoff, ctx);
        self.motion = if flags & SWITCH_REDUCED != 0 {
            panel::initial_motion(true)
        } else {
            handoff.pose
        };
        self.last = now;
        self.settled = flags & SWITCH_REDUCED != 0;
        true
    }

    fn step_scroll(&mut self, seconds: f64, reduced: bool) -> bool {
        let (next, done) = smooth_wheel_step(
            self.menu.scroll_value(),
            self.scroll_target,
            seconds,
            reduced,
        );
        if (next - self.menu.scroll_value()).abs() > 1e-6 {
            self.menu.set_scroll(next);
            self.dirty = true;
        }
        done
    }

    fn sync_glass(
        &mut self,
        (surface, now): (&Surface, f64),
        (settings, reduced): (&super::NotchSettings, bool),
        button: crate::canvas::Rect,
    ) -> Result<()> {
        if self.glass.sync(
            (self.hwnd, surface.scale, now),
            (settings, reduced, surface.renderer.live_glass()),
            button,
            &mut self.handoff,
        )? {
            self.morph = StatusMenuMorph::default();
            self.motion = panel::initial_motion(true);
            self.dirty = true;
        }
        Ok(())
    }

    fn render_at(
        &mut self,
        (locale, accent): (&LocaleService, &str),
        layout: (POINT, RECT, f64),
        (now, switch_flags): (f64, u8),
    ) -> Result<()> {
        let reduced = switch_flags & SWITCH_REDUCED != 0;
        let elapsed = (now - self.last) / 1000.0;
        let seconds = if self.settled && !self.morph.moving() {
            0.0
        } else {
            elapsed
        };
        self.last = now;
        let scroll_done = self.step_scroll(seconds, reduced);
        self.dirty |= self.view.animating();
        let view_seconds = if self.settled {
            elapsed.clamp(0.0, 1.0 / 60.0)
        } else {
            seconds
        };
        self.view.advance_menu(&self.menu, view_seconds, reduced);
        self.view
            .set_morphing(self.glass.enabled() || self.morph.moving());
        if self.dirty {
            let _overlay = self
                .glass
                .enabled()
                .then(crate::canvas::GlassOverlay::begin);
            self.view.draw(&self.menu, locale, accent)?;
        }
        let seeded = self.seed_handoff(layout, (now, switch_flags));
        let step_s = if seeded { 0.0 } else { seconds };
        let spring_s = if self.menu.page == Page::Network {
            step_s / 1.75
        } else {
            step_s
        };
        let was_moving = !self.settled;
        self.settled = step_menu_surface(&mut self.motion, spring_s, reduced)
            && self.morph.advance(step_s, reduced)
            && !self.view.animating()
            && scroll_done;
        self.dirty |= was_moving && self.settled;
        Ok(())
    }

    fn paint_closing_submenu(
        &mut self,
        close: SubmenuClose,
        bounds: RECT,
        (now, scale): (f64, f64),
    ) -> Result<bool> {
        if close.step(&mut self.motion, now) {
            return Ok(true);
        }
        let base = self.rest_origin.unwrap_or(POINT {
            x: bounds.left,
            y: bounds.top,
        });
        let pos = submenu_window_pos(
            base,
            (self.view.width, self.view.height),
            close.origin,
            (self.motion, scale),
        );
        let image = self.morph.presented(&self.view.image);
        let _ = panel::upload(&mut self.surface, image, self.motion, scale)?;
        let surface = self.surface.as_ref().ok_or("Missing closing submenu")?;
        surface.show_at(
            self.hwnd,
            pos,
            crate::render::byte(255.0 * self.motion.opacity),
        )?;
        Ok(false)
    }

    fn paint_closing(&mut self, now: f64, scale: f64) -> Result<bool> {
        let Some(closing) = self.closing else {
            return Ok(true);
        };
        let Some(bounds) = self.last_bounds else {
            return Ok(true);
        };
        if self.glass.enabled() {
            return self
                .glass
                .close((self.hwnd, &mut self.surface), &self.view.image, now);
        }
        match closing {
            PanelClose::Root(fade) => fade.paint(
                (&mut self.motion, Some(bounds)),
                (self.hwnd, &mut self.surface),
                ((&self.morph, &self.view.image), (now, scale)),
            ),
            PanelClose::Submenu(close) => self.paint_closing_submenu(close, bounds, (now, scale)),
        }
    }

    fn upload_and_show(
        &mut self,
        (pos, target): (POINT, (f64, f64)),
        (pose, scale): (MenuSurfaceMotionState, f64),
        changed: bool,
    ) -> Result<()> {
        let first = self.surface.is_none();
        if self.glass.enabled() {
            self.bounds = self.glass.present(
                (self.hwnd, &mut self.surface),
                (&self.view.image, self.dirty),
                (self.bounds, (LEFT, TOP)),
            )?;
            self.last_bounds = Some(self.bounds);
        } else {
            let composed = self.morph.compose(&self.view.image, target, scale);
            let source = composed.unwrap_or(&self.view.image);
            if changed {
                panel::upload(&mut self.surface, source, pose, scale)?;
            }
            let surface = self.surface.as_ref().ok_or("Missing network surface")?;
            surface.show_at(self.hwnd, pos, crate::render::byte(255.0 * pose.opacity))?;
        }
        self.dirty = false;
        if first {
            if self.menu.page == Page::Network {
                panel::show(self.hwnd);
            } else {
                // SAFETY: The UI thread owns this window and changes its visibility synchronously.
                unsafe {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                }
            }
            self.outgoing = None;
        }
        Ok(())
    }

    fn place_panel(
        &mut self,
        (anchor, work): (POINT, RECT),
        (target, size): ((f64, f64), (f64, f64)),
        (pose, scale): (MenuSurfaceMotionState, f64),
    ) -> (POINT, RECT) {
        let (sx, sy) = (scale * pose.scale_x, scale * pose.scale_y);
        if self.menu.page == Page::Network {
            let mut pos = POINT {
                x: anchor.x + round((93.0 - (93.0 + LEFT) * pose.scale_x + pose.x) * scale),
                y: anchor.y + round((pose.y - TOP * pose.scale_y) * scale),
            };
            let bounds = panel::fit_panel(&mut pos, work, (sx, sy), size);
            return (pos, bounds);
        }
        let mut rest = POINT {
            x: anchor.x - round(LEFT * scale),
            y: anchor.y - round(TOP * scale),
        };
        let clamped = panel::fit_panel(&mut rest, work, (scale, scale), target);
        let base = POINT {
            x: clamped.left,
            y: clamped.top,
        };
        self.rest_origin = Some(base);
        let pos = submenu_window_pos(base, target, self.submenu_origin, (pose, scale));
        let bounds = RECT {
            left: pos.x + round(LEFT * sx),
            top: pos.y + round(TOP * sy),
            right: pos.x + round((LEFT + size.0) * sx),
            bottom: pos.y + round((TOP + size.1) * sy),
        };
        (pos, bounds)
    }

    fn present(&mut self, anchor: POINT, work: RECT, scale: f64) -> Result<()> {
        let changed = self.dirty || !self.settled || self.morph.moving();
        let target = (self.view.width, self.view.height);
        self.morph.retarget_size(target);
        let mut pose = self.motion;
        let (dx, dy) = self.morph.offset();
        pose.x += dx;
        pose.y += dy;
        let size = self.morph.current_size(target);
        let (pos, bounds) = self.place_panel((anchor, work), (target, size), (pose, scale));
        if !self.glass.enabled()
            && !changed
            && self.bounds.left == bounds.left
            && self.bounds.top == bounds.top
        {
            return Ok(());
        }
        self.bounds = bounds;
        self.last_bounds = Some(bounds);
        self.upload_and_show((pos, target), (pose, scale), changed)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Pointer and keyboard gestures must resolve to the same row action"
    )]
    fn input(&mut self, msg: &MSG, scale: f64) -> Option<Action> {
        let [x_low, x_high, y_low, y_high, ..] = msg.lParam.to_le_bytes();
        let x = f64::from(i16::from_le_bytes([x_low, x_high])) / scale / self.motion.scale_x;
        let y = f64::from(i16::from_le_bytes([y_low, y_high])) / scale / self.motion.scale_y;
        let bar = self.menu.scrollbar(self.view.width);
        if msg.message == super::RELEASE {
            // SAFETY: Ignore a previous drag's release when this popup owns a new capture.
            if unsafe { GetCapture() } != self.hwnd {
                self.grip = None;
            }
            return None;
        }
        if matches!(msg.message, WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP)
            && let Some(offset) = panel::scroll_pointer(
                self.hwnd,
                &mut self.grip,
                (bar, self.menu.scroll_value()),
                (msg.message, (x, y)),
            )
        {
            self.menu.set_scroll(offset);
            self.scroll_target = self.menu.scroll_value();
            self.menu.focus = None;
            self.pressed = None;
            self.view.set_pressed(None);
            self.view.select(&self.menu, true);
            self.dirty = true;
            panel::set_cursor(self.hwnd, panel::CursorKind::Hand);
            return None;
        }
        let hit = self.view.hit(&self.menu, (x, y));
        let old = self.menu.focus;
        let mut latch_changed = false;
        let mut request = None;
        match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                panel::set_cursor(
                    self.hwnd,
                    if hit.is_some() || bar.is_some_and(|b| b.contains((x, y))) {
                        panel::CursorKind::Hand
                    } else {
                        panel::CursorKind::Arrow
                    },
                );
                if msg.message == WM_MOUSEMOVE {
                    let inside = in_menu_surface((x, y), (self.view.width, self.view.height));
                    latch_changed = self.view.set_highlight_latch(inside && hit.is_none());
                    let dragged = self.view.drag_button((x, y));
                    if old == hit && !latch_changed {
                        self.dirty |= dragged;
                        return None;
                    }
                } else {
                    let _ = self.view.set_highlight_latch(false);
                }
                self.menu.focus = hit;
                if msg.message == WM_LBUTTONDOWN {
                    self.pressed = hit.zip(self.menu.selected().cloned());
                    self.view
                        .set_pressed(self.pressed.as_ref().map(|(i, _)| *i));
                    self.view.drag_button((x, y));
                } else {
                    if let Some((i, _)) = &self.pressed {
                        self.view.set_pressed(hit.filter(|index| index == i));
                    }
                    if let Some(Action::Open(page)) = self.menu.selected() {
                        request = Some(Action::Open(*page));
                    }
                }
            }
            WM_LBUTTONUP => {
                self.view.set_pressed(None);
                if let Some((index, action)) = self.pressed.take()
                    && Some(index) == hit
                    && self
                        .menu
                        .rows
                        .get(index)
                        .is_some_and(|r| r.enabled() && r.action == action)
                {
                    request = Some(action);
                }
            }
            super::WM_MOUSELEAVE => {
                self.tracking_leave = false;
                panel::set_cursor(self.hwnd, panel::CursorKind::Arrow);
                latch_changed = self.view.set_highlight_latch(false);
                self.menu.focus = None;
                self.pressed = None;
                self.view.set_pressed(None);
            }
            WM_MOUSEWHEEL => {
                let delta = super::coalesce_wheel_delta(msg.hwnd, msg);
                let point = panel::wheel_point(self.last_bounds, msg.pt, scale, self.motion);
                if delta == 0
                    || self.grip.is_some()
                    || !bar
                        .zip(point)
                        .is_some_and(|(bar, (_, y))| bar.in_viewport(y))
                {
                    return None;
                }
                latch_changed =
                    self.view.set_highlight_latch(false) || self.pressed.take().is_some();
                self.view.set_pressed(None);
                self.menu.focus = None;
                let step = -f64::from(delta) / 120.0 * 36.0;
                self.scroll_target = (self.scroll_target + step).clamp(0.0, self.menu.max_scroll());
            }
            WM_KEYDOWN => {
                let _ = self.view.set_highlight_latch(false);
                let key = u16::try_from(msg.wParam).ok()?;
                match key {
                    VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                        if matches!(key, VK_HOME | VK_END) {
                            self.menu.edge(key == VK_END);
                        } else {
                            self.menu.page_by(key == VK_NEXT);
                        }
                        self.scroll_target = self.menu.scroll_value();
                        self.dirty = true;
                    }
                    VK_UP => {
                        self.menu.navigate(true);
                        self.scroll_target = self.menu.scroll_value();
                    }
                    VK_DOWN | VK_TAB => {
                        self.menu.navigate(key == VK_TAB && panel::shift_down());
                        self.scroll_target = self.menu.scroll_value();
                    }
                    VK_RETURN | VK_SPACE => request = self.menu.selected().cloned(),
                    VK_RIGHT if matches!(self.menu.selected(), Some(Action::Open(_))) => {
                        request = self.menu.selected().cloned();
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        self.dirty |= old != self.menu.focus
            || latch_changed
            || matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONUP);
        if msg.message == WM_KEYDOWN {
            self.view.select(&self.menu, true);
        }
        request
    }
}

const NET_FETCHING: u8 = 1 << 0;
const NET_MEASURING: u8 = 1 << 1;
const NET_COPY_LATENCY: u8 = 1 << 2;
const NET_PUBLIC_TIMEOUT: u8 = 1 << 3;

#[derive(Clone, Copy, Default)]
struct NetworkLayout {
    anchor: POINT,
    work: RECT,
    button: crate::canvas::Rect,
}

struct Popup {
    root: Panel,
    glass_layout: Option<NetworkLayout>,
    frame_due: Option<(Instant, Duration)>,
    pending_submenu: Option<(Page, f64)>,
    child: Option<Panel>,
    closing_children: Vec<Panel>,
    lookup: Lookup,
    latency: Option<String>,
    flags: u8,
}

impl Popup {
    fn defer_frame(&mut self, layout: NetworkLayout, start: Instant) -> bool {
        if self.frame_due.is_some_and(|(due, _)| start < due) && self.moving() {
            self.glass_layout = Some(layout);
            return true;
        }
        false
    }

    fn moving(&self) -> bool {
        self.root.closing.is_some()
            || !self.root.settled
            || self.root.morph.moving()
            || self.root.glass.moving()
            || self.root.scroll_moving()
            || self.child.as_ref().is_some_and(|child| {
                child.closing.is_some()
                    || !child.settled
                    || child.glass.moving()
                    || child.scroll_moving()
            })
            || !self.closing_children.is_empty()
    }

    fn expire_feedback(&mut self, now: f64) -> bool {
        let root = self.root.expire_feedback(now);
        let child = self
            .child
            .as_mut()
            .is_some_and(|child| child.expire_feedback(now));
        root || child
    }

    fn paint_closing_children(&mut self, now: f64, scale: f64) -> Result<()> {
        let mut i = 0;
        while i < self.closing_children.len() {
            if self.closing_children[i].paint_closing(now, scale)? {
                self.closing_children.remove(i);
            } else {
                i += 1;
            }
        }
        Ok(())
    }

    fn present_root(
        &mut self,
        layout: NetworkLayout,
        (surface, now): (&Surface, f64),
        (settings, reduced): (&super::NotchSettings, bool),
    ) -> Result<()> {
        let switch_flags = (u8::from(settings.enable_blur_effects && !reduced) * SWITCH_BLUR)
            | (u8::from(reduced) * SWITCH_REDUCED);
        self.root
            .sync_glass((surface, now), (settings, reduced), layout.button)?;
        self.root.render_at(
            (&surface.renderer.locale, &settings.accent_color),
            (layout.anchor, layout.work, surface.scale),
            (now, switch_flags),
        )?;
        self.root.present(layout.anchor, layout.work, surface.scale)
    }

    fn present_children(
        &mut self,
        (work, submenu): (RECT, &mut Option<RECT>),
        (surface, now): (&Surface, f64),
        (settings, reduced): (&super::NotchSettings, bool),
    ) -> Result<()> {
        let scale = surface.scale;
        let switch_flags = u8::from(reduced) * SWITCH_REDUCED;
        self.paint_closing_children(now, scale)?;
        if let Some(child) = &mut self.child
            && let Some(index) = submenu_row_index(&self.root.menu, child.menu.page)
        {
            let pos = submenu_anchor(
                self.root.bounds,
                work,
                scale,
                (self.root.menu.top(index), child.view.width),
            );
            let side = if pos.x < self.root.bounds.left {
                SubmenuSide::Left
            } else {
                SubmenuSide::Right
            };
            let row = submenu_button(self.root.bounds, scale, &self.root.menu, index, side);
            child.sync_glass((surface, now), (settings, reduced), row)?;
            child.glass.set_submenu();
            let style = (&surface.renderer.locale, settings.accent_color.as_str());
            child.render_at(style, (pos, work, scale), (now, switch_flags))?;
            child.present(pos, work, scale)?;
            *submenu = Some(child.bounds);
        }
        Ok(())
    }

    fn take_due_submenu(&mut self, now: f64) -> Option<Page> {
        let (page, due) = self.pending_submenu?;
        if now < due {
            return None;
        }
        self.pending_submenu = None;
        (self.root.menu.selected() == Some(&Action::Open(page))).then_some(page)
    }

    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn take_flag(&mut self, bit: u8) -> bool {
        let was = self.flag(bit);
        self.set_flag(bit, false);
        was
    }

    fn clear_feedback(&mut self, action: &Action) {
        for panel in std::iter::once(&mut self.root).chain(self.child.iter_mut()) {
            panel.feedback.retain(|item| item.action != *action);
        }
    }

    fn start_lookup(&mut self, action: &Action, locale: &LocaleService, local: bool) {
        match self.lookup.start(action.clone(), local, true) {
            Ok(()) if *action == Action::PublicIp => {
                self.set_flag(NET_FETCHING, true);
                self.set_flag(NET_PUBLIC_TIMEOUT, false);
            }
            Ok(()) => {
                self.set_flag(NET_MEASURING, true);
                self.latency = None;
            }
            Err(error) => {
                report(format_args!("Network lookup: {error}"));
                if *action == Action::PublicIp {
                    self.set_flag(NET_PUBLIC_TIMEOUT, true);
                } else {
                    self.latency = Some(locale.get("network.timeout"));
                }
            }
        }
    }

    fn retire_child(&mut self, now: f64, reduced: bool) {
        if let Some(mut old) = self.child.take() {
            panel::end_drag(old.hwnd, &mut old.grip);
            if reduced || old.last_bounds.is_none() || old.motion.opacity <= 0.001 {
                return;
            }
            old.closing = Some(PanelClose::Submenu(SubmenuClose::start(
                old.motion,
                old.submenu_origin,
                now,
            )));
            self.closing_children.push(old);
        }
    }

    fn back(&mut self, now: f64, reduced: bool) {
        if self.child.is_some() {
            self.retire_child(now, reduced);
            // SAFETY: root still belongs to this popup on this UI thread.
            unsafe {
                SetFocus(self.root.hwnd);
            }
        }
    }

    fn feedback(&mut self, action: &Action, key: &'static str, now: f64) {
        let panel = self
            .child
            .as_mut()
            .filter(|child| child.menu.rows.iter().any(|row| &row.action == action))
            .unwrap_or(&mut self.root);
        panel.feedback(action, key, now);
    }

    fn copy(&mut self, action: &Action, value: &str, now: f64) {
        let message = match clipboard_win32::copy_text(self.root.hwnd, value) {
            Ok(()) => "debug.copied",
            Err(error) => {
                report(format_args!("Network clipboard: {error}"));
                "clipboard.error"
            }
        };
        self.feedback(action, message, now);
    }

    fn receive(&mut self, now: f64, locale: &LocaleService) -> bool {
        let results = self.lookup.drain();
        if results.is_empty() {
            return false;
        }
        for reply in results {
            let mut copy = reply.copy;
            if matches!(reply.action, Action::Latency(_)) {
                self.set_flag(NET_MEASURING, false);
                copy |= self.take_flag(NET_COPY_LATENCY);
                self.latency = Some(
                    reply
                        .value
                        .clone()
                        .unwrap_or_else(|| locale.get("network.timeout")),
                );
            } else {
                self.set_flag(NET_FETCHING, false);
                self.set_flag(NET_PUBLIC_TIMEOUT, reply.value.is_none());
            }
            if copy && let Some(value) = reply.value {
                self.copy(&reply.action, &value, now);
            }
        }
        true
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Reconcile both visible menus with the same snapshot and local-only policy"
    )]
    fn refresh(
        &mut self,
        data: &Snapshot,
        locale: &LocaleService,
        local: bool,
        pending: &[Action],
    ) {
        self.root.update(data, locale, local);
        if let Some(sub) = &mut self.child {
            if let Some(index) = submenu_row_index(&self.root.menu, sub.menu.page) {
                self.root.menu.focus = self
                    .pending_submenu
                    .and_then(|(page, _)| submenu_row_index(&self.root.menu, page))
                    .or(Some(index));
                sub.update(data, locale, local);
            } else {
                self.back(0.0, true);
            }
        }
        let (fetching, public_timeout) = (self.flag(NET_FETCHING), self.flag(NET_PUBLIC_TIMEOUT));
        for panel in std::iter::once(&mut self.root).chain(self.child.iter_mut()) {
            for action in pending {
                panel.menu.set_pending(action);
            }
            for (index, row) in panel.menu.rows.iter_mut().enumerate() {
                if matches!(row.action, Action::Latency(_))
                    && let Some(value) = &self.latency
                {
                    row.detail.clone_from(value);
                }
                if fetching && row.action == Action::PublicIp {
                    row.detail = "...".into();
                } else if public_timeout && row.action == Action::PublicIp {
                    row.detail = locale.get("network.timeout");
                } else if let Some(item) = panel
                    .feedback
                    .iter()
                    .find(|item| item.index == index && item.action == row.action)
                {
                    row.detail = locale.get(item.key);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    data: Snapshot,
    worker: Option<Worker>,
    popup: Option<Popup>,
    pending: Vec<Action>,
}

impl Session {
    pub(super) fn close(
        &mut self,
        layer: &mut super::desktop_layer::Layer,
        clicks: &mut super::visibility::Clicks,
    ) {
        if let Some(popup) = self.popup.take() {
            if popup.root.closing.is_none() {
                layer.defer_topmost(std::time::Instant::now());
                if let Some(worker) = &mut self.worker {
                    worker.visible(false);
                }
            }
            clicks.popup = None;
            clicks.submenu = None;
        }
    }

    pub(super) fn begin_close(
        &mut self,
        now: f64,
        instant: bool,
        layer: &mut super::desktop_layer::Layer,
    ) -> bool {
        if instant
            || self
                .popup
                .as_ref()
                .is_none_or(|p| p.root.last_bounds.is_none())
        {
            return false;
        }
        if let Some(popup) = &mut self.popup
            && popup.root.closing.is_none()
        {
            layer.defer_topmost(std::time::Instant::now());
            if popup.root.glass.enabled() {
                popup.retire_child(now, false);
            } else {
                popup.child = None;
                popup.closing_children.clear();
            }
            popup.root.closing = Some(PanelClose::Root(panel::CloseFade::start(
                popup.root.motion,
                now,
            )));
            if let Some(worker) = &mut self.worker {
                worker.visible(false);
            }
        }
        true
    }

    fn sync_worker(
        &mut self,
        hwnd: HWND,
        (indicator_visible, probe, trace_active): (bool, bool, bool),
        network_icon: &mut Option<u32>,
    ) -> Result<()> {
        let active = indicator_visible || self.open() || !self.pending.is_empty();
        if !active {
            self.worker = None;
            return Ok(());
        }
        if self.worker.is_none() && (!probe || trace_active) {
            if !probe && network_icon.is_none() {
                *network_icon = Some(icon(&self.data));
            }
            self.worker = Some(Worker::start(hwnd as isize)?);
        }
        Ok(())
    }

    fn begin_lookup(&mut self, hwnd: HWND, (probe, local): (bool, bool)) -> (Lookup, bool) {
        let lookup = Lookup::new(hwnd as isize);
        if probe {
            return (lookup, false);
        }
        if let Some(worker) = &mut self.worker {
            worker.visible(true);
        }
        let measuring = match lookup.start(Action::Latency(local), local, false) {
            Ok(()) => true,
            Err(error) => {
                report(format_args!("Network latency: {error}"));
                false
            }
        };
        (lookup, measuring)
    }

    fn drain_updates(
        &mut self,
        now: f64,
        (locale, local): (&LocaleService, bool),
        network_icon: &mut Option<u32>,
    ) -> bool {
        let mut changed = false;
        if let Some(worker) = &self.worker {
            for update in worker.drain() {
                match update {
                    Update::Status(revision, data) => {
                        *network_icon = Some(icon(&data));
                        if revision == 0 || self.open() {
                            self.data = *data;
                        } else {
                            self.data.update_header(*data);
                        }
                    }
                    Update::Completed(owner, action, success) => {
                        self.pending.retain(|item| item != &action);
                        if !success
                            && worker.revision() == owner
                            && let Some(popup) =
                                self.popup.as_mut().filter(|p| p.root.closing.is_none())
                        {
                            popup.feedback(&action, "clipboard.error", now);
                        }
                    }
                }
                changed = true;
            }
        }
        if let Some(popup) = self.popup.as_mut().filter(|p| p.root.closing.is_none()) {
            changed |= popup.receive(now, locale);
        }
        if changed && self.open() {
            self.refresh(locale, local);
        }
        changed
    }

    pub(super) fn owns(&self, hwnd: HWND) -> bool {
        self.popup.as_ref().is_some_and(|p| {
            p.root.hwnd == hwnd
                || p.child.as_ref().is_some_and(|s| s.hwnd == hwnd)
                || p.closing_children.iter().any(|s| s.hwnd == hwnd)
        })
    }

    pub(super) fn open(&self) -> bool {
        self.popup
            .as_ref()
            .is_some_and(|p| p.root.closing.is_none())
    }

    pub(super) fn anchor(&self) -> Option<POINT> {
        self.popup
            .as_ref()
            .filter(|p| p.root.closing.is_none())
            .and_then(|p| p.root.last_bounds)
            .map(|r| POINT {
                x: r.left,
                y: r.top,
            })
    }

    pub(super) fn capture_handoff(&self, scale: f64) -> Option<StatusMenuHandoff> {
        self.popup.as_ref()?.root.capture_handoff(scale)
    }

    pub(super) fn detach_hwnd(&mut self) -> Option<panel::OutgoingWindow> {
        let popup = self.popup.as_mut().filter(|p| p.root.closing.is_none())?;
        panel::end_drag(popup.root.hwnd, &mut popup.root.grip);
        panel::OutgoingWindow::take(&mut popup.root.hwnd)
    }

    pub(super) fn schedule_frame(
        &mut self,
        clock: &super::frame_clock::FrameClock,
        settings: &super::NotchSettings,
    ) {
        if let Some(popup) = &mut self.popup {
            popup.frame_due =
                (popup.glass_layout.is_some() && popup.root.closing.is_none() && popup.moving())
                    .then(|| clock.menu_deadline(popup.frame_due, settings));
        }
    }

    pub(super) fn frame_deadline(&self) -> Option<(HWND, Instant)> {
        let popup = self.popup.as_ref().filter(|p| p.root.closing.is_none())?;
        Some((popup.root.hwnd, popup.frame_due?.0))
    }

    pub(super) fn moving(&self) -> bool {
        self.frame_deadline().is_none() && self.popup.as_ref().is_some_and(Popup::moving)
    }

    fn feedback_until(&self) -> Option<f64> {
        let popup = self.popup.as_ref().filter(|p| p.root.closing.is_none())?;
        std::iter::once(&popup.root)
            .chain(popup.child.iter())
            .flat_map(|panel| panel.feedback.iter().map(|item| item.until))
            .chain(popup.pending_submenu.map(|(_, due)| due))
            .reduce(f64::min)
    }

    pub(super) fn repaint_due(&self, now: f64) -> bool {
        self.moving() || self.feedback_until().is_some_and(|due| now >= due)
    }

    pub(super) fn feedback_delay(&self, now: f64) -> Option<std::time::Duration> {
        let remaining = (self.feedback_until()? - now).max(1.0);
        Some(std::time::Duration::from_secs_f64(remaining / 1000.0))
    }

    fn refresh(&mut self, locale: &LocaleService, local: bool) {
        if let Some(popup) = &mut self.popup {
            popup.refresh(&self.data, locale, local, &self.pending);
        }
    }
}

#[derive(Clone, Copy)]
enum SubmenuTrigger {
    Hover,
    Click,
    Keyboard,
}

impl Session {
    fn network_anchor(frame: &Frame, offset: f64, scale: f64) -> POINT {
        let area = HIT_AREA.get();
        let usage = f64::from(frame.page == NotchView::AiUsage);
        POINT {
            x: area.right - round((offset + usage - frame.controls.dx[2] + 93.0) * scale),
            y: area.top + round((41.0 + frame.network_y + usage) * scale),
        }
    }
}

impl StatusMenus<'_> {
    fn present_network(&mut self, layout: NetworkLayout, now: f64) -> Result<()> {
        let network = &mut self.status.network;
        let Some(popup) = &mut network.popup else {
            return Ok(());
        };
        let settings = &self.view.settings;
        if popup.expire_feedback(now) {
            popup.refresh(
                &network.data,
                &self.surface.renderer.locale,
                settings.enable_local_only_mode,
                &network.pending,
            );
        }
        let style = (settings, self.reduced_motion);
        popup.present_root(layout, (self.surface, now), style)?;
        self.clicks.popup = Some(popup.root.bounds);
        self.clicks.submenu = None;
        popup.present_children(
            (layout.work, &mut self.clicks.submenu),
            (self.surface, now),
            style,
        )?;
        popup.glass_layout = (popup.root.glass.enabled()
            && (popup.child.is_some() || !popup.closing_children.is_empty()))
        .then_some(layout);
        Ok(())
    }

    fn open_due_network_submenu(&mut self, now: f64) -> Result<()> {
        if let Some(page) = self
            .status
            .network
            .popup
            .as_mut()
            .and_then(|popup| popup.take_due_submenu(now))
        {
            self.open_network_submenu(page, now, SubmenuTrigger::Hover)?;
        }
        Ok(())
    }

    pub(super) fn paint_network_frame(&mut self, now: f64) -> Result<bool> {
        let Some(layout) = self
            .status
            .network
            .popup
            .as_ref()
            .filter(|popup| popup.root.closing.is_none())
            .and_then(|popup| popup.glass_layout)
        else {
            return Ok(false);
        };
        self.open_due_network_submenu(now)?;
        self.present_network(layout, now)?;
        Ok(true)
    }

    pub(super) fn sync_network(&mut self, trace_active: bool) -> Result<()> {
        if !self.view.settings.show_network_indicator {
            panel::StatusMenu::Network.close(self);
            self.status.network = Session::default();
            self.view.network_icon = None;
            return Ok(());
        }
        let indicator_visible = !self.visibility.hidden()
            && !matches!(
                self.view.target(),
                NotchView::Compact | NotchView::Secondary
            );
        self.status.network.sync_worker(
            self.hwnd,
            (indicator_visible, self.probe, trace_active),
            &mut self.view.network_icon,
        )
    }

    pub(super) fn refresh_network(&mut self, now: f64) -> bool {
        let changed = self.status.network.drain_updates(
            now,
            (
                &self.surface.renderer.locale,
                self.view.settings.enable_local_only_mode,
            ),
            &mut self.view.network_icon,
        );
        changed && self.view.target() != NotchView::Compact
    }

    pub(super) fn toggle_network(&mut self, now: f64) -> Result<()> {
        if self.status.network.open() {
            panel::StatusMenu::Network.dismiss(self, now);
            return Ok(());
        }
        let (handoff, outgoing) = panel::StatusMenu::Network.begin_switch(self);
        if self.probe {
            self.status.network.data = crate::network::sample();
        }
        let root = Panel::new(self, Page::Network, now, (handoff, outgoing))?;
        let local = self.view.settings.enable_local_only_mode;
        let (lookup, measuring) = self
            .status
            .network
            .begin_lookup(self.hwnd, (self.probe, local));
        self.status.network.popup = Some(Popup {
            root,
            glass_layout: None,
            frame_due: None,
            child: None,
            pending_submenu: None,
            closing_children: Vec::new(),
            lookup,
            latency: (!measuring && !self.probe)
                .then(|| self.surface.renderer.locale.get("network.timeout")),
            flags: if measuring { NET_MEASURING } else { 0 },
        });
        self.status
            .network
            .refresh(&self.surface.renderer.locale, local);
        Ok(())
    }

    pub(super) fn paint_network(&mut self, frame: &Frame, now: f64, start: Instant) -> Result<()> {
        let Some(popup) = &mut self.status.network.popup else {
            return Ok(());
        };
        if popup.root.closing.is_some() {
            popup.paint_closing_children(now, self.surface.scale)?;
            if popup.closing_children.is_empty()
                && popup.root.paint_closing(now, self.surface.scale)?
            {
                panel::StatusMenu::Network.close(self);
            }
            return Ok(());
        }
        let Some(offset) = panel::StatusMenu::Network.presentation_offset(self, frame, now) else {
            return Ok(());
        };
        self.open_due_network_submenu(now)?;
        let context = self.surface.menu_frame(
            (frame, offset, now),
            self.center,
            (&self.view.settings, self.reduced_motion),
        );
        let layout = NetworkLayout {
            anchor: Session::network_anchor(frame, offset, context.scale),
            work: panel::work_area(context.center)?,
            button: context.button(panel::StatusMenu::Network),
        };
        if let Some(popup) = &mut self.status.network.popup
            && popup.defer_frame(layout, start)
        {
            return Ok(());
        }
        self.present_network(layout, now)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Shared dispatch preserves keyboard focus across popup boundaries"
    )]
    pub(super) fn network_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let Some(popup) = &mut self.status.network.popup else {
            return Ok(false);
        };
        if popup.root.closing.is_some() || popup.closing_children.iter().any(|s| s.hwnd == msg.hwnd)
        {
            if !panel::is_status_input(msg.message) {
                super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
            }
            return Ok(false);
        }
        if panel::repeat_activation(msg) {
            return Ok(false);
        }
        let key = (msg.message == WM_KEYDOWN)
            .then(|| u16::try_from(msg.wParam))
            .transpose()?;
        if msg.message == WM_CLOSE {
            panel::StatusMenu::Network.dismiss(self, now);
            return Ok(true);
        }
        let reduced = self.reduced_motion || self.probe;
        if key.is_some()
            || matches!(
                msg.message,
                WM_LBUTTONDOWN | WM_MOUSEWHEEL | super::WM_MOUSELEAVE
            )
        {
            popup.pending_submenu = None;
        }
        if matches!(key, Some(VK_LEFT | VK_ESCAPE)) {
            if popup.child.is_some() {
                popup.back(now, reduced);
                popup.root.view.select(&popup.root.menu, true);
                popup.root.dirty = true;
                self.clicks.submenu = None;
            } else if key != Some(VK_LEFT) {
                panel::StatusMenu::Network.escape(self, now);
            }
            return Ok(true);
        }
        if !matches!(
            msg.message,
            WM_MOUSEMOVE
                | super::WM_MOUSELEAVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_MOUSEWHEEL
                | WM_KEYDOWN
                | super::RELEASE
                | WM_RBUTTONUP
        ) {
            super::WindowInput::dispatch(self.hwnd, self.clipboard, msg);
            return Ok(false);
        }
        let child = popup.child.as_mut().filter(|s| {
            (s.hwnd == msg.hwnd && msg.message != WM_MOUSEWHEEL)
                || key.is_some()
                || (msg.message == WM_MOUSEWHEEL
                    && (s.bounds.left..s.bounds.right).contains(&msg.pt.x)
                    && (s.bounds.top..s.bounds.bottom).contains(&msg.pt.y))
        });
        let in_child = child.is_some();
        let target = child.unwrap_or(&mut popup.root);
        if msg.message == WM_MOUSEMOVE && !target.tracking_leave {
            super::WindowInput::track_window_leave(target.hwnd)?;
            target.tracking_leave = true;
        }
        let previous_focus = target.menu.focus;
        let request = target.input(msg, self.surface.scale);
        if msg.message == WM_MOUSEMOVE && (previous_focus != target.menu.focus || in_child) {
            popup.pending_submenu = None;
        }
        if msg.message == WM_MOUSEWHEEL {
            let moving = target.scroll_moving();
            if reduced || self.probe {
                if moving {
                    target.menu.set_scroll(target.scroll_target);
                    target.dirty = true;
                }
            } else if moving && target.settled {
                target.last = now;
                target.settled = false;
            }
        }
        let dirty = target.dirty;
        if msg.hwnd == popup.root.hwnd && key.is_none() && popup.child.is_some() {
            if popup.root.menu.focus.is_none() {
                if let Some(sub) = &popup.child {
                    popup.root.menu.focus = popup
                        .root
                        .menu
                        .rows
                        .iter()
                        .position(|row| row.action == Action::Open(sub.menu.page));
                }
            } else if !matches!(popup.root.menu.selected(), Some(Action::Open(_))) {
                popup.back(now, reduced);
            }
        }
        let Some(action) = request else {
            if dirty && in_child && popup.glass_layout.is_some() {
                if popup.frame_due.is_none() {
                    self.paint_network_frame(now)?;
                    self.needs_schedule = true;
                }
                return Ok(false);
            }
            if !dirty && msg.message == WM_MOUSEWHEEL && self.status.network.moving() {
                self.needs_schedule = true;
            }
            return Ok(dirty);
        };
        let local = self.view.settings.enable_local_only_mode;
        if let Action::Open(page) = action {
            if msg.message == WM_MOUSEMOVE {
                if popup.child.as_ref().is_none_or(|s| s.menu.page != page) {
                    if popup.glass_layout.is_some()
                        && popup.child.as_ref().is_some_and(|sub| sub.glass.enabled())
                    {
                        popup.pending_submenu = Some((page, now));
                        if popup.frame_due.is_none() {
                            self.paint_network_frame(now)?;
                            self.needs_schedule = true;
                        }
                        return Ok(false);
                    }
                    let delay = if popup.root.glass.enabled() {
                        network_view::HOVER_SECONDS * 1000.
                    } else {
                        180.
                    };
                    popup.pending_submenu = Some((page, now + delay));
                }
                return Ok(dirty);
            }
            let trigger = if key.is_some() {
                SubmenuTrigger::Keyboard
            } else {
                SubmenuTrigger::Click
            };
            self.open_network_submenu(page, now, trigger)?;
        } else if !self.probe {
            self.network_action(action, now);
        }
        self.status
            .network
            .refresh(&self.surface.renderer.locale, local);
        Ok(true)
    }

    fn open_network_submenu(
        &mut self,
        page: Page,
        now: f64,
        trigger: SubmenuTrigger,
    ) -> Result<()> {
        let Some(popup) = self.status.network.popup.as_mut() else {
            return Ok(());
        };
        if popup
            .child
            .as_ref()
            .is_some_and(|sub| sub.menu.page == page)
        {
            return Ok(());
        }
        let reduced = self.reduced_motion || self.probe;
        let keyboard = matches!(trigger, SubmenuTrigger::Keyboard);
        if let Some(child) = popup.child.as_mut().filter(|sub| sub.glass.enabled()) {
            let menu = Menu::new(
                page,
                &self.status.network.data,
                &self.surface.renderer.locale,
                self.view.settings.enable_local_only_mode,
            );
            child.switch_submenu(menu, self.surface.scale, now, reduced)?;
        } else {
            let root_bounds = popup.root.bounds;
            let row_metrics =
                submenu_row_index(&popup.root.menu, page).map_or((6.0, 36.0), |index| {
                    (
                        popup.root.menu.top(index),
                        popup.root.menu.rows[index].height(),
                    )
                });
            let work = panel::work_area(self.center)?;
            let snap = self.reduced_motion || keyboard;
            let sub =
                Panel::new_submenu(self, (page, now, snap), (root_bounds, work), row_metrics)?;
            if let Some(menu) = &mut self.status.network.popup {
                menu.retire_child(now, reduced);
                menu.child = Some(sub);
            }
        }
        if keyboard
            && let Some(sub) = self
                .status
                .network
                .popup
                .as_mut()
                .and_then(|menu| menu.child.as_mut())
        {
            sub.menu.navigate(false);
            sub.view.select(&sub.menu, true);
        }
        if !self.probe && !matches!(trigger, SubmenuTrigger::Hover) {
            crate::sounds::play(&self.view.settings, InteractionCue::Menu);
        }
        Ok(())
    }

    fn play_network_cue(&self, action: &Action) {
        let cue = match action {
            Action::Airplane(true) => InteractionCue::ToggleOn,
            Action::Airplane(false) => InteractionCue::ToggleOff,
            Action::Copy(_) => InteractionCue::Confirm,
            _ => InteractionCue::Click,
        };
        crate::sounds::play(&self.view.settings, cue);
    }

    fn network_action(&mut self, action: Action, now: f64) {
        let local = self.view.settings.enable_local_only_mode;
        if matches!(action, Action::Disabled | Action::Selected)
            || self.status.network.pending.contains(&action)
        {
            return;
        }
        self.play_network_cue(&action);
        let net = &mut self.status.network;
        let Some(popup) = &mut net.popup else {
            return;
        };
        if !matches!(action, Action::Copy(_)) {
            popup.clear_feedback(&action);
        }
        match &action {
            Action::Copy(value) => popup.copy(&action, value, now),
            Action::Latency(_) if popup.flag(NET_MEASURING) => {
                popup.set_flag(NET_COPY_LATENCY, true);
            }
            Action::PublicIp if popup.flag(NET_FETCHING) || local => {}
            Action::PublicIp | Action::Latency(_) => {
                popup.start_lookup(&action, &self.surface.renderer.locale, local);
            }
            Action::Airplane(_) | Action::Request { .. } => {
                let worker = net.worker.as_ref();
                if worker.is_some_and(|w| w.submit(action.clone())) {
                    net.pending.push(action);
                } else {
                    popup.feedback(&action, "clipboard.error", now);
                }
            }
            _ => {}
        }
    }
}
