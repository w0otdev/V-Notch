use super::animation::tray_ease_out;
use super::{CardMenu, Hit, MENU_ROW_H, MenuNavKey, MotionMode, Tween};
use crate::motion::{mix, progress};
use vnotch_core::clipboard::EntryId;
use vnotch_core::foundation::math::{
    MenuNavStepInput, MenuSurfaceMotionState, NavHoverSpringState, NavHoverStepInput,
    NavPillSpringState, step_menu_highlight, step_menu_surface, step_nav_hover,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPill {
    pub top: f64,
    pub height: f64,
    pub width_scale: f64,
    pub opacity: f64,
    pub danger: f64,
    pub press: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuSurfacePose {
    pub scale_x: f64,
    pub scale_y: f64,
    pub opacity: f64,
    pub x: f64,
    pub y: f64,
    pub anchor: (f64, f64),
}

#[derive(Clone, Copy, Debug)]
struct ClosingSurface {
    liquid: bool,
    start: f64,
    from_opacity: f64,
    from_scale_x: f64,
    from_scale_y: f64,
    from_x: f64,
    from_y: f64,
    anchor: (f64, f64),
    pose: MenuSurfacePose,
}

impl ClosingSurface {
    fn from_state(
        surface: &MenuSurfaceMotionState,
        anchor: (f64, f64),
        now: f64,
        liquid: bool,
    ) -> Self {
        let from_opacity = surface.opacity.clamp(0.0, 1.0);
        let from_scale_x = surface.scale_x.clamp(0.85, 1.05);
        let from_scale_y = surface.scale_y.clamp(0.85, 1.05);
        let pose = MenuSurfacePose {
            scale_x: from_scale_x,
            scale_y: from_scale_y,
            opacity: from_opacity,
            x: surface.x,
            y: surface.y,
            anchor,
        };
        Self {
            liquid,
            start: now,
            from_opacity,
            from_scale_x,
            from_scale_y,
            from_x: surface.x,
            from_y: surface.y,
            anchor,
            pose,
        }
    }

    fn step(&mut self, now: f64) -> bool {
        if self.liquid {
            self.pose.opacity = self.from_opacity
                * crate::menu_motion::menu_progress((now - self.start) * 0.001, true);
            return self.pose.opacity > 0.;
        }
        let t = progress(now - self.start, 150.0);
        let eased = tray_ease_out(t);
        self.pose = MenuSurfacePose {
            scale_x: mix(self.from_scale_x, 0.97, eased),
            scale_y: mix(self.from_scale_y, 0.98, eased),
            opacity: mix(self.from_opacity, 0.0, eased),
            x: mix(self.from_x, (self.anchor.0 - 0.5) * 6.0, eased),
            y: mix(self.from_y, (self.anchor.1 - 0.5) * 6.0, eased),
            anchor: self.anchor,
        };
        t < 1.0
    }
}

#[derive(Clone, Debug)]
pub struct ClosingMenu {
    pub id: EntryId,
    pub x: f64,
    pub y: f64,
    surface: ClosingSurface,
    pub opacity: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub anchor: (f64, f64),
}

impl ClosingMenu {
    fn new((id, x, y): (EntryId, f64, f64), surface: ClosingSurface) -> Self {
        let pose = surface.pose;
        Self {
            id,
            x,
            y,
            surface,
            opacity: pose.opacity,
            scale_x: pose.scale_x,
            scale_y: pose.scale_y,
            offset_x: pose.x,
            offset_y: pose.y,
            anchor: pose.anchor,
        }
    }

    fn step(&mut self, now: f64) -> bool {
        let alive = self.surface.step(now);
        let pose = self.surface.pose;
        self.opacity = pose.opacity;
        self.scale_x = pose.scale_x;
        self.scale_y = pose.scale_y;
        self.offset_x = pose.x;
        self.offset_y = pose.y;
        alive
    }
}

struct HighlightPill {
    shape: NavPillSpringState,
    fade: NavHoverSpringState,
    press: Tween,
    target: (f64, f64),
    state: PillState,
    moving: bool,
}

impl Default for HighlightPill {
    fn default() -> Self {
        Self {
            shape: NavPillSpringState {
                top: 0.0,
                bottom: MENU_ROW_H,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            },
            fade: NavHoverSpringState {
                y: 0.0,
                y_velocity: 0.0,
                opacity: 0.0,
                opacity_velocity: 0.0,
                selected_opacity: 0.0,
                selected_velocity: 0.0,
            },
            press: Tween::default(),
            target: (0.0, MENU_ROW_H),
            state: PillState::Unset,
            moving: false,
        }
    }
}

impl HighlightPill {
    fn select(&mut self, row: Option<(f64, f64)>, reduced: bool) {
        if let Some((top, height)) = row {
            if self.state == PillState::Unset || (!self.moving && self.fade.opacity <= f64::EPSILON)
            {
                self.shape = NavPillSpringState {
                    top,
                    bottom: top + height,
                    top_velocity: 0.0,
                    bottom_velocity: 0.0,
                    width_scale: 1.0,
                    width_velocity: 0.0,
                };
            }
            self.target = (top, height);
            self.state = PillState::Visible;
        } else if self.state == PillState::Visible {
            self.state = PillState::Hidden;
        }
        self.step_spring(0.0, reduced);
    }

    fn set_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        let duration = if pressed { 80.0 } else { 180.0 };
        let target = if pressed { 1.0 } else { 0.0 };
        self.press.retarget_mode(target, (now, duration), mode);
    }

    fn active(&self) -> bool {
        self.moving || self.press.running
    }

    fn step_spring(&mut self, seconds: f64, reduced: bool) {
        let hidden = reduced || (!self.moving && self.fade.opacity <= f64::EPSILON);
        let (_, shape_done) = step_menu_highlight(
            &mut self.shape,
            MenuNavStepInput {
                target_y: self.target.0,
                item_height: self.target.1,
                elapsed_seconds: seconds,
                reduced_motion: hidden,
            },
        );
        let fade_done = step_nav_hover(
            &mut self.fade,
            NavHoverStepInput {
                target_y: 0.0,
                visible: self.state == PillState::Visible,
                selected: false,
                elapsed_seconds: seconds,
                reduced_motion: reduced,
            },
        );
        self.moving = !(shape_done && fade_done);
    }

    fn pill(&self, danger: f64) -> Option<MenuPill> {
        if self.fade.opacity <= 0.001 {
            return None;
        }
        Some(MenuPill {
            top: self.shape.top,
            height: (self.shape.bottom - self.shape.top).max(1.0),
            width_scale: self.shape.width_scale,
            opacity: self.fade.opacity.clamp(0.0, 1.0),
            danger: danger.clamp(0.0, 1.0),
            press: self.press.value.clamp(0.0, 1.0),
        })
    }
}

struct SubmenuMotion {
    surface: MenuSurfaceMotionState,
    anchor: (f64, f64),
    moving: bool,
    highlight: HighlightPill,
}

impl SubmenuMotion {
    fn open(anchor: (f64, f64), mode: MotionMode) -> Self {
        let mut surface = settled_menu_surface();
        let moving = mode != MotionMode::Reduced;
        if moving {
            surface.scale_x = 0.98;
            surface.scale_y = 0.987;
            surface.opacity = 0.0;
            surface.x = (anchor.0 - 0.5) * 6.0;
            surface.y = (anchor.1 - 0.5) * 6.0;
        }
        Self {
            surface,
            anchor,
            moving,
            highlight: HighlightPill::default(),
        }
    }

    fn active(&self) -> bool {
        self.moving || self.highlight.active()
    }

    fn step_springs(&mut self, seconds: f64, reduced: bool, liquid: bool) {
        if self.moving {
            self.moving = !step_surface(&mut self.surface, seconds, reduced, liquid);
        }
        if self.highlight.moving {
            self.highlight.step_spring(seconds, reduced);
        }
    }

    fn pose(&self) -> MenuSurfacePose {
        MenuSurfacePose {
            scale_x: self.surface.scale_x.clamp(0.85, 1.05),
            scale_y: self.surface.scale_y.clamp(0.85, 1.05),
            opacity: self.surface.opacity.clamp(0.0, 1.0),
            x: self.surface.x,
            y: self.surface.y,
            anchor: self.anchor,
        }
    }
}

fn step_surface(
    surface: &mut MenuSurfaceMotionState,
    seconds: f64,
    reduced: bool,
    liquid: bool,
) -> bool {
    if liquid {
        crate::menu_motion::step_liquid_open(surface, seconds, reduced)
    } else {
        step_menu_surface(surface, seconds, reduced)
    }
}

fn settled_menu_surface() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 1.0,
        scale_y: 1.0,
        opacity: 1.0,
        x: 0.0,
        y: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}

#[derive(Default, PartialEq, Eq)]
enum PillState {
    #[default]
    Unset,
    Visible,
    Hidden,
}

pub(crate) struct MenuMotion {
    pub(crate) liquid: bool,
    highlight: HighlightPill,
    surface: MenuSurfaceMotionState,
    anchor: (f64, f64),
    danger: Tween,
    surface_moving: bool,
    last: f64,
    closing: Option<ClosingMenu>,
    submenu: Option<SubmenuMotion>,
    closing_submenu: Option<ClosingSurface>,
}

impl Default for MenuMotion {
    fn default() -> Self {
        Self {
            liquid: false,
            highlight: HighlightPill::default(),
            surface: settled_menu_surface(),
            anchor: (0.0, 0.05),
            danger: Tween::default(),
            surface_moving: false,
            last: 0.0,
            closing: None,
            submenu: None,
            closing_submenu: None,
        }
    }
}

impl MenuMotion {
    pub(super) fn submenu_open(&self) -> bool {
        self.submenu.is_some()
    }

    pub(super) fn navigate(
        &mut self,
        (menu, pos): (&CardMenu<'_>, (f64, f64)),
        (hover, key): (&Hit, MenuNavKey),
        (now, mode): (f64, MotionMode),
    ) -> Option<Hit> {
        let submenu = self.submenu.is_some();
        match key {
            MenuNavKey::Up | MenuNavKey::Down => {
                menu.cycle_hit(hover, (submenu, key == MenuNavKey::Up))
            }
            MenuNavKey::Left if submenu => {
                self.close_submenu(now, mode);
                Some(Hit::Groups)
            }
            MenuNavKey::Right | MenuNavKey::Enter if !submenu && *hover == Hit::Groups => {
                let first = menu.group_items().into_iter().next();
                self.open_submenu(menu.submenu_anchor(pos), now, mode);
                first.map(|(id, ..)| Hit::Assign(id))
            }
            _ => None,
        }
    }

    pub(super) fn finish_action(&mut self, menu: (EntryId, f64, f64), now: f64, mode: MotionMode) {
        if self.last > 0.0 || self.surface_moving {
            self.start_close(menu, now, mode);
        } else {
            self.closing = None;
        }
    }

    pub(crate) fn clear_closing(&mut self) {
        self.closing = None;
    }

    pub(super) fn sync_hover(
        &mut self,
        (menu, pos): (&CardMenu<'_>, (f64, f64)),
        hit: &Hit,
        (now, mode): (f64, MotionMode),
    ) {
        if *hit == Hit::Groups {
            self.open_submenu(menu.submenu_anchor(pos), now, mode);
        } else if !matches!(hit, Hit::Assign(_)) && hit.is_menu_action() {
            self.close_submenu(now, mode);
        }
        let row = menu.row_rect(hit);
        let sub_row = menu.submenu_row_rect(hit);
        let danger = row.is_some_and(|entry| entry.2);
        self.select(
            row.map(|(top, height, _)| (top, height)),
            (now, mode),
            danger,
        );
        self.select_submenu(sub_row, (now, mode));
    }

    pub(crate) fn closing_menu(&self) -> Option<&ClosingMenu> {
        self.closing.as_ref()
    }

    pub(super) fn reset(
        &mut self,
        anchor: (f64, f64),
        animate_open: bool,
        (now, mode): (f64, MotionMode),
    ) {
        let closing = self.closing.take();
        let liquid = self.liquid;
        *self = Self {
            liquid,
            ..Self::default()
        };
        self.anchor = anchor;
        self.last = now;
        if animate_open && mode != MotionMode::Reduced {
            self.surface.scale_x = 0.95;
            self.surface.scale_y = 0.9675;
            self.surface.opacity = 0.0;
            self.surface.x = if anchor.0 <= 0.5 { -6.0 } else { 6.0 };
            self.surface.y = if anchor.1 <= 0.5 { -4.0 } else { 4.0 };
            self.surface_moving = true;
        } else if !animate_open {
            self.closing = closing;
        }
    }

    pub(super) fn start_close(&mut self, menu: (EntryId, f64, f64), now: f64, mode: MotionMode) {
        let reduced = mode == MotionMode::Reduced;
        if self.surface_moving {
            let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
            if seconds > 0.0 || reduced {
                self.surface_moving =
                    !step_surface(&mut self.surface, seconds, reduced, self.liquid);
            }
            self.last = now;
        }
        self.submenu = None;
        self.closing_submenu = None;
        if reduced {
            self.closing = None;
            return;
        }
        let surface = ClosingSurface::from_state(&self.surface, self.anchor, now, self.liquid);
        self.closing = Some(ClosingMenu::new(menu, surface));
    }

    pub(super) fn open_submenu(&mut self, anchor: (f64, f64), now: f64, mode: MotionMode) {
        if self.submenu.is_some() {
            return;
        }
        self.last = now;
        let mut sub = SubmenuMotion::open(anchor, mode);
        if let Some(closing) = self.closing_submenu.take()
            && self.liquid
            && closing.liquid
            && sub.moving
        {
            sub.surface = settled_menu_surface();
            sub.surface.opacity = closing.pose.opacity;
        }
        self.submenu = Some(sub);
    }

    pub(super) fn close_submenu(&mut self, now: f64, mode: MotionMode) {
        let Some(mut sub) = self.submenu.take() else {
            return;
        };
        if mode == MotionMode::Reduced {
            self.closing_submenu = None;
            return;
        }
        if sub.moving {
            let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
            if seconds > 0.0 {
                let _ = step_surface(&mut sub.surface, seconds, false, self.liquid);
            }
            self.last = now;
        }
        self.closing_submenu = Some(ClosingSurface::from_state(
            &sub.surface,
            sub.anchor,
            now,
            self.liquid,
        ));
    }

    fn select(&mut self, row: Option<(f64, f64)>, (now, mode): (f64, MotionMode), danger: bool) {
        self.step(now, mode);
        self.last = now;
        if row.is_some() {
            let danger_target = if danger { 1.0 } else { 0.0 };
            self.danger.retarget_mode(danger_target, (now, 140.0), mode);
        }
        self.highlight.select(row, mode == MotionMode::Reduced);
    }

    fn select_submenu(&mut self, row: Option<(f64, f64)>, (now, mode): (f64, MotionMode)) {
        self.step(now, mode);
        self.last = now;
        if let Some(sub) = &mut self.submenu {
            sub.highlight.select(row, mode == MotionMode::Reduced);
        }
    }

    pub(super) fn set_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        self.highlight.set_pressed(pressed, now, mode);
    }

    pub(super) fn set_submenu_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        if let Some(sub) = &mut self.submenu {
            sub.highlight.set_pressed(pressed, now, mode);
        }
    }

    pub(super) fn active(&self) -> bool {
        self.highlight.active()
            || self.surface_moving
            || self.danger.running
            || self.closing.is_some()
            || self.closing_submenu.is_some()
            || self.submenu.as_ref().is_some_and(SubmenuMotion::active)
    }

    fn step_springs(&mut self, seconds: f64, reduced: bool) {
        if seconds <= 0.0 && !reduced {
            return;
        }
        if self.highlight.moving {
            self.highlight.step_spring(seconds, reduced);
        }
        if self.surface_moving {
            self.surface_moving = !step_surface(&mut self.surface, seconds, reduced, self.liquid);
        }
        if let Some(sub) = &mut self.submenu {
            sub.step_springs(seconds, reduced, self.liquid);
        }
    }

    fn step_closing(&mut self, now: f64) {
        if let Some(closing) = &mut self.closing
            && !closing.step(now)
        {
            self.closing = None;
        }
        if let Some(sub) = &mut self.closing_submenu
            && !sub.step(now)
        {
            self.closing_submenu = None;
        }
    }

    pub(super) fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        if !self.active() {
            return false;
        }
        let reduced = mode == MotionMode::Reduced;
        let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
        self.last = now;
        self.step_springs(seconds, reduced);
        if reduced && self.liquid {
            self.closing = None;
            self.closing_submenu = None;
        } else {
            self.step_closing(now);
        }
        self.danger.step(now);
        self.highlight.press.step(now);
        if let Some(sub) = &mut self.submenu {
            sub.highlight.press.step(now);
        }
        true
    }

    pub(crate) fn pill(&self) -> Option<MenuPill> {
        self.highlight.pill(self.danger.value)
    }

    pub(crate) fn submenu_pill(&self) -> Option<MenuPill> {
        self.submenu
            .as_ref()
            .and_then(|sub| sub.highlight.pill(0.0))
    }

    pub(crate) fn surface_pose(&self) -> MenuSurfacePose {
        MenuSurfacePose {
            scale_x: self.surface.scale_x.clamp(0.85, 1.05),
            scale_y: self.surface.scale_y.clamp(0.85, 1.05),
            opacity: self.surface.opacity.clamp(0.0, 1.0),
            x: self.surface.x,
            y: self.surface.y,
            anchor: self.anchor,
        }
    }

    pub(crate) fn submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.submenu.as_ref().map(SubmenuMotion::pose)
    }

    pub(crate) fn closing_submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.closing_submenu.as_ref().map(|sub| sub.pose)
    }
}
