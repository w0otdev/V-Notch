//! Status bar hit testing and independent drag slots from MainWindow.ControlCenterDrag.cs.
use crate::motion::{
    Curve, Frame, PressBounce, SoftSpring, ValueTween, back_out_amp, exponential, mix, progress,
    spline,
};
use crate::settings_editor::{CONTROLS, List, control_offsets, order};
use vnotch_core::platform::NotchView;
use vnotch_core::settings::NotchSettings;

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame {
            page: NotchView::Media,
            widget: true,
            width: 480.0,
            ..Frame::default()
        }
    }

    #[test]
    fn update_slot_follows_bluetooth_even_when_battery_is_hidden() {
        let mut data = NotchSettings {
            control_center_order: "settings,bluetooth,battery,display,network".into(),
            show_settings_button: true,
            show_battery_indicator: true,
            ..Default::default()
        };
        let mut frame = frame();
        frame.nav_alpha = 1.0;
        frame.update_alpha = 1.0;
        for visible in [true, false] {
            data.show_battery_indicator = visible;
            let badge = UpdateBadge::new(&data);
            let pose = badge.sample(&mut frame, 0.0);
            let settings = frame.width - control_offsets(&data)[4].unwrap();
            assert!((pose.x - settings).abs() < 1e-9);
            assert!((frame.controls.dx[4] + 30.0).abs() < 1e-9);
            assert!(pose.hit((pose.x, pose.y)));
            assert!(!pose.hit((settings - 30.0, pose.y)));
            frame.controls = Positions::default();
        }
    }

    #[test]
    fn update_pulse_stops_when_reduced_and_hover_retargets_from_the_current_scale() {
        let mut badge = UpdateBadge::new(&NotchSettings::default());
        let mut frame = frame();
        frame.nav_alpha = 1.0;
        frame.update_alpha = 1.0;
        assert!(badge.hover(true, 0.0));
        let enlarged = badge.sample(&mut frame, 95.0);
        assert!(enlarged.scale > 1.0);
        assert!(badge.hover(false, 95.0));
        assert!((badge.sample(&mut frame, 95.0).scale - enlarged.scale).abs() < 1e-9);
        assert!((badge.sample(&mut frame, 400.0).alpha - 0.45).abs() < 1e-9);
        assert!((badge.sample(&mut frame, 1300.0).alpha - 0.225).abs() < 1e-9);
        badge.reduced = true;
        assert!((badge.sample(&mut frame, 1300.0).alpha - 0.45).abs() < 1e-9);
    }

    #[test]
    fn shifted_control_can_be_clicked_and_dragged_from_its_displayed_position() -> crate::Result<()>
    {
        let data = NotchSettings {
            show_display_indicator: true,
            control_center_order: "display,bluetooth,battery,network,settings".into(),
            ..Default::default()
        };
        let mut frame = frame();
        frame.nav_alpha = 1.0;
        frame.update_alpha = 1.0;
        let badge = UpdateBadge::new(&data);
        frame.update = Some(badge.sample(&mut frame, 0.0));
        let x = frame.width - control_offsets(&data)[3].unwrap() - 30.0;
        let mut controls = Controls::new()?;
        assert!(controls.press(&data, &frame, (x, 14.0)));
        assert_eq!(controls.release(&data, 0.0, Some(x)), Release::Display);
        assert!(controls.press(&data, &frame, (x, 14.0)));
        controls.move_to(x + 5.0, 1.0);
        assert!((controls.pose(1.0).dx[3] - 5.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn hit_padding_follows_the_displayed_slot_and_chooses_the_nearest_neighbor() -> crate::Result<()>
    {
        let data = NotchSettings {
            show_display_indicator: true,
            show_network_indicator: true,
            control_center_order: "display,network,battery,bluetooth,settings".into(),
            ..Default::default()
        };
        let frame = frame();
        let (x, y) = Controls::slot_center(&data, &frame, 3).unwrap();
        let adjacent = Controls::slot_center(&data, &frame, 2).unwrap().0;
        assert_eq!(Controls::hit_control(&data, &frame, (x, y + 16.0)), Some(3));
        assert_eq!(Controls::hit_control(&data, &frame, (x, y + 18.0)), None);
        assert_eq!(Controls::hit_control(&data, &frame, (adjacent, y)), Some(2));
        let mut controls = Controls::new()?;
        assert!(controls.press(&data, &frame, (x, y + 16.0)));
        assert_eq!(controls.release(&data, 10.0, Some(x)), Release::Display);
        Ok(())
    }

    #[test]
    fn display_click_follows_reordered_visible_slot() -> crate::Result<()> {
        let mut data = NotchSettings {
            show_display_indicator: true,
            control_center_order: "display,network,battery,bluetooth,settings".into(),
            ..NotchSettings::default()
        };
        let mut controls = Controls::new()?;
        let x = 480.0 - control_offsets(&data)[3].unwrap();
        assert!(controls.press(&data, &frame(), (x, 14.0)));
        assert_eq!(controls.release(&data, 0.0, Some(x)), Release::Display);
        data.show_display_indicator = false;
        assert!(!Controls::status_hit(&data, &frame(), (x, 14.0), 3));
        Ok(())
    }

    #[test]
    fn network_focus_follows_the_animated_icon() {
        let data = NotchSettings {
            show_network_indicator: true,
            ..Default::default()
        };
        let mut frame = frame();
        frame.status_y = -16.0;
        frame.network_y = 12.0;
        let center = Controls::slot_center(&data, &frame, 2).unwrap();
        assert_eq!(center.1, 26.0);
        assert_eq!(Controls::hit_control(&data, &frame, center), Some(2));
    }

    #[test]
    fn moving_down_into_network_menu_keeps_it_open_until_release() -> crate::Result<()> {
        let mut data = NotchSettings::default();
        data.show_network_indicator = true;
        let x = 480.0 - control_offsets(&data)[2].unwrap();
        let mut controls = Controls::new()?;
        assert!(controls.press(&data, &frame(), (x, 14.0)));
        controls.track_menu_motion((x + 6.0, 30.0));
        controls.move_to(x + 6.0, 5.0);
        controls.track_menu_motion((x + 90.0, 70.0));
        controls.move_to(x + 90.0, 10.0);
        assert!(!controls.dragging());
        assert_eq!(
            controls.release(&data, 15.0, Some(x + 90.0)),
            Release::Network
        );

        assert!(controls.press(&data, &frame(), (x, 14.0)));
        controls.track_menu_motion((x - 30.0, 80.0));
        assert_eq!(
            controls.release(&data, 20.0, Some(x - 30.0)),
            Release::Network
        );

        assert!(controls.press(&data, &frame(), (x, 14.0)));
        controls.track_menu_motion((x + 12.0, 16.0));
        controls.move_to(x + 12.0, 25.0);
        controls.track_menu_motion((x + 12.0, 70.0));
        assert!(controls.dragging());
        Ok(())
    }

    #[test]
    fn network_click_requires_a_visible_slot_and_a_matching_release() -> crate::Result<()> {
        let mut data = NotchSettings::default();
        data.show_network_indicator = true;
        let mut controls = Controls::new()?;
        let x = 480.0 - control_offsets(&data)[2].unwrap();
        assert!(controls.press(&data, &frame(), (x, 14.0)));
        assert_eq!(controls.release(&data, 0.0, Some(x)), Release::Network);
        assert!(controls.press(&data, &frame(), (x, 14.0)));
        assert_eq!(
            controls.release(&data, 0.0, Some(x + 22.0)),
            Release::Cancel
        );
        data.show_network_indicator = false;
        assert!(!Controls::status_hit(&data, &frame(), (x, 14.0), 2));
        Ok(())
    }

    #[test]
    fn dragging_bluetooth_and_battery_preserves_the_hidden_network_slot() -> crate::Result<()> {
        let data = NotchSettings {
            show_network_indicator: false,
            ..Default::default()
        };
        for (id, expected) in [
            (0, "battery,display,network,settings,bluetooth"),
            (1, "bluetooth,display,network,settings,battery"),
        ] {
            let mut controls = Controls::new()?;
            let x = 480.0 - control_offsets(&data)[id].unwrap();
            assert!(controls.press(&data, &frame(), (x, 14.0)));
            controls.move_to(x + 800.0, 0.0);
            let pose = controls.pose(360.0);
            assert!(pose.dx[id] > 0.0);
            assert_eq!(pose.dx[4], -width(id));
            assert_eq!(pose.dx[2], 0.0);
            assert_eq!(
                controls.release(&data, 360.0, Some(x + 800.0)),
                Release::Moved(expected.into())
            );
            assert_eq!(controls.pose(720.0), Positions::default());
        }
        Ok(())
    }

    #[test]
    fn crossing_more_slots_does_not_restart_the_previous_neighbors() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        assert!(controls.press(&data, &frame(), (453.0, 14.0)));
        controls.move_to(410.0, 0.0);
        let uninterrupted = controls.pose(133.0).dx[3];
        controls.move_to(379.0, 100.0);
        let pose = controls.pose(133.0);
        assert_eq!(pose.dx[3], uninterrupted);
        assert!(pose.dx[2] > 0.0 && pose.dx[2] < pose.dx[3]);
        Ok(())
    }

    #[test]
    fn battery_drop_matches_the_360_ms_wpf_slide() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        assert!(controls.press(&data, &frame(), (359.0, 14.0)));
        controls.move_to(435.0, 0.0);
        assert!(matches!(
            controls.release(&data, 400.0, Some(435.0)),
            Release::Moved(_)
        ));
        assert_eq!(controls.pose(400.0).dx[1], 16.0);
        assert!((controls.pose(400.0 + 1000.0 / 60.0).dx[1] - 14.279_959).abs() < 0.01);
        assert!(controls.animating(759.0));
        assert!(!controls.animating(760.0));
        Ok(())
    }

    #[test]
    fn release_uses_last_pointer_even_if_the_intermediate_message_was_coalesced()
    -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        assert!(controls.press(&data, &frame(), (325.0, 14.0)));
        controls.move_to(470.0, 10.0);
        assert_eq!(
            controls.release(&data, 40.0, Some(375.0)),
            Release::Moved("battery,bluetooth,network,display,settings".into())
        );
        Ok(())
    }

    #[test]
    fn charge_rollover_preserves_the_grabbed_slot_until_release() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        let mut current = frame();
        current.battery.label = Some(99);
        let offset = current.battery.offset(&control_offsets(&data), 1).unwrap();
        let x = current.width - offset;
        assert!(controls.press(&data, &current, (x, 14.0)));
        controls.move_to(x + 65.0, 20.0);
        let mut full = current.battery;
        full.label = Some(100);
        assert_eq!(controls.battery_pose(full), current.battery);
        assert!(matches!(
            controls.release(&data, 100.0, Some(x + 65.0)),
            Release::Moved(_)
        ));
        assert_eq!(controls.battery_pose(full), full);
        Ok(())
    }

    #[test]
    fn clipboard_settings_uses_the_unpadded_twenty_eight_dip_button() {
        let frame = Frame {
            page: NotchView::Secondary,
            width: 920.0,
            ..Frame::default()
        };
        let data = NotchSettings {
            show_settings_button: true,
            ..Default::default()
        };
        let (x, y) = Controls::slot_center(&data, &frame, 4).unwrap();
        assert!(Controls::status_hit(&data, &frame, (x - 13.5, y), 4));
        assert!(!Controls::status_hit(&data, &frame, (x + 14.5, y), 4));
    }

    #[test]
    fn settings_opens_only_on_matching_release_and_a_lost_capture_reverts() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        assert!(controls.press(&data, &frame(), (453.0, 14.0)));
        controls.move_to(451.0, 15.0);
        assert_eq!(
            controls.release(&data, 35.0, Some(451.0)),
            Release::Settings
        );
        assert!(controls.press(&data, &frame(), (453.0, 14.0)));
        controls.move_to(390.0, 70.0);
        assert_eq!(controls.release(&data, 190.0, None), Release::Cancel);
        assert!(controls.animating(191.0));
        assert_eq!(controls.pose(550.0), Positions::default());
        let mut tray = frame();
        tray.page = NotchView::Secondary;
        assert!(!controls.press(&data, &tray, (453.0, 14.0)));
        Ok(())
    }

    #[test]
    fn control_hover_and_press_bounce_settle_to_idle() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        let current = frame();
        assert!(controls.hover((&data, &current), Some((453.0, 14.0)), (0.0, false)));
        assert!(controls.animating(75.0));
        assert!(controls.pose(75.0).hover[4] > 0.5);
        controls.trigger_press(4, 100.0, false);
        assert!(controls.pose(180.0).press[4] < -0.1);
        assert!(controls.hover((&data, &current), None, (200.0, false)));
        assert!(!controls.animating(600.0));
        assert_eq!(controls.pose(600.0), Positions::default());
        Ok(())
    }

    #[test]
    fn pointer_jitter_during_press_preserves_hover_until_drag_lifts() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        let current = frame();
        assert!(controls.hover((&data, &current), Some((453.0, 14.0)), (0.0, true)));
        assert!(controls.press(&data, &current, (453.0, 14.0)));
        controls.move_to(452.0, 10.0);
        assert!(!controls.dragging());
        assert!(!controls.hover((&data, &current), Some((452.0, 14.0)), (10.0, true)));
        assert!((controls.pose(10.0).hover[4] - 1.0).abs() < 1e-9);
        controls.move_to(420.0, 20.0);
        assert!(controls.dragging());
        assert!(controls.hover((&data, &current), Some((420.0, 14.0)), (20.0, true)));
        assert!(controls.pose(20.0).hover[4].abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn hiding_battery_keeps_bluetooth_slot_visible_and_clickable() -> crate::Result<()> {
        let mut data = NotchSettings {
            show_battery_indicator: false,
            show_bluetooth_indicator: true,
            ..Default::default()
        };
        let offsets = control_offsets(&data);
        assert!(offsets[0].is_some() && offsets[1].is_none());
        let x = 480.0 - offsets[0].unwrap();
        let mut controls = Controls::new()?;
        assert!(controls.press(&data, &frame(), (x, 14.0)));
        assert_eq!(controls.release(&data, 0.0, Some(x)), Release::Bluetooth);
        data.show_bluetooth_indicator = false;
        assert!(control_offsets(&data)[0].is_none());
        assert!(!Controls::status_hit(&data, &frame(), (x, 14.0), 0));
        Ok(())
    }

    #[test]
    fn single_visible_control_cannot_drag_and_reduced_motion_snaps_reorder() -> crate::Result<()> {
        let solo = NotchSettings {
            show_bluetooth_indicator: false,
            show_battery_indicator: false,
            show_network_indicator: false,
            show_display_indicator: false,
            show_settings_button: true,
            ..Default::default()
        };
        let mut controls = Controls::new()?;
        let x = 480.0 - control_offsets(&solo)[4].unwrap();
        assert!(controls.press(&solo, &frame(), (x, 14.0)));
        controls.move_to(x - 60.0, 10.0);
        assert!(!controls.dragging());
        assert_eq!(
            controls.release(&solo, 20.0, Some(x - 60.0)),
            Release::Cancel
        );
        assert!(!controls.animating(20.0));
        assert!(controls.press(&solo, &frame(), (x, 14.0)));
        assert_eq!(controls.release(&solo, 30.0, Some(x)), Release::Settings);
        let data = NotchSettings::default();
        controls.reduced = true;
        assert!(controls.press(&data, &frame(), (359.0, 14.0)));
        controls.move_to(435.0, 40.0);
        assert!(controls.dragging());
        assert!(!controls.animating(40.0));
        assert!(matches!(
            controls.release(&data, 50.0, Some(435.0)),
            Release::Moved(_)
        ));
        assert!(!controls.animating(50.0));
        Ok(())
    }

    #[test]
    fn settings_gear_hover_scales_and_rotates_with_wpf_curves() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        let current = frame();
        assert!(controls.hover((&data, &current), Some((453.0, 14.0)), (0.0, false)));
        let mid = controls.pose(180.0);
        assert!(mid.scale_delta[4] > 0.14);
        assert!(mid.settings_spin > 40.0 && mid.settings_spin < 87.0);
        let settled = controls.pose(520.0);
        assert!((settled.scale_delta[4] - 0.18).abs() < 1e-6);
        assert!((settled.settings_spin - 87.0).abs() < 1e-6);
        assert!(!controls.animating(520.0));
        let bat_x = current.width - control_offsets(&data)[1].unwrap();
        assert!(controls.hover((&data, &current), Some((bat_x, 14.0)), (600.0, false)));
        assert!((controls.pose(820.0).scale_delta[1] - 0.10).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn update_badge_animates_entrance_exit_and_hover_state() {
        let mut badge = UpdateBadge::new(&NotchSettings::default());
        badge.started = Some(100.0);
        let mut current = frame();
        current.nav_alpha = 1.0;
        current.update_alpha = 1.0;
        assert!(badge.transition_animating(200.0));
        assert!(!badge.hover_animating(200.0));
        let entering = badge.sample(&mut current, 200.0);
        assert!(entering.y < 14.0 && entering.alpha > 0.0);
        assert!(!badge.transition_animating(500.0));
        assert!(badge.hover(true, 500.0));
        assert!(badge.hover_animating(550.0));
        assert!(!badge.hover_animating(700.0));
        badge.begin_exit(800.0);
        assert!(badge.transition_animating(900.0));
        assert!(!badge.exit_finished(900.0));
        assert!(badge.exit_finished(1100.0));
        assert!(badge.sample(&mut current, 1100.0).alpha.abs() < 1e-9);
    }

    #[test]
    fn update_badge_holds_pulse_keeps_fixed_hover_opacity_and_defers_start() {
        let mut badge = UpdateBadge::new(&NotchSettings::default());
        badge.start_or_defer(100.0, false);
        assert!(!badge.transition_animating(150.0));
        let mut current = frame();
        current.nav_alpha = 1.0;
        current.update_alpha = 1.0;
        assert!(badge.sample(&mut current, 200.0).alpha.abs() < 1e-9);
        badge.ensure_started(500.0);
        assert!(badge.transition_animating(600.0));
        assert!(badge.hover(true, 900.0));
        let hovered = badge.sample(&mut current, 1080.0);
        assert!((hovered.scale - 1.10).abs() < 1e-6);
        assert!(hovered.alpha <= 0.45 + 1e-6);
        badge.begin_exit(1100.0);
        badge.start_or_defer(1150.0, true);
        assert!(!badge.is_exiting());
        assert_eq!(badge.started, Some(1150.0));
    }

    #[test]
    fn retarget_order_springs_moved_controls_and_snaps_when_reduced() -> crate::Result<()> {
        let old = NotchSettings::default();
        let next = NotchSettings {
            control_center_order: "settings,display,network,battery,bluetooth".into(),
            ..Default::default()
        };
        let mut controls = Controls::new()?;
        controls.retarget_order(
            (&old, &next),
            (crate::battery::Pose::default(), false),
            100.0,
        );
        assert!(controls.animating(200.0));
        assert!(controls.pose(100.0).dx[0].abs() > 1.0);
        assert!(!controls.animating(460.0));
        assert!(controls.pose(460.0).dx[0].abs() < 1e-6);
        controls.reduced = true;
        controls.retarget_order(
            (&next, &old),
            (crate::battery::Pose::default(), false),
            500.0,
        );
        assert!(!controls.animating(500.0));
        assert!(controls.pose(500.0).dx[0].abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn network_press_and_status_hover_curves_match_wpf() -> crate::Result<()> {
        let mut controls = Controls::new()?;
        let data = NotchSettings::default();
        let current = frame();
        for id in [0, 1, 3] {
            controls.trigger_press(id, 100.0, false);
            assert!(controls.pose(175.0).press[id].abs() < 1e-9);
        }
        controls.trigger_press(2, 100.0, false);
        assert!((controls.pose(175.0).press[2] + 0.10).abs() < 1e-6);
        assert!(controls.pose(290.0).press[2] > 0.0);
        assert!(controls.pose(340.0).press[2].abs() < 1e-9);
        let disp_x = current.width - control_offsets(&data)[3].unwrap();
        assert!(controls.hover((&data, &current), Some((disp_x, 14.0)), (400.0, false)));
        assert!((controls.pose(490.0).scale_delta[3] - 0.06).abs() < 1e-6);
        let bt_x = current.width - control_offsets(&data)[0].unwrap();
        assert!(controls.hover((&data, &current), Some((bt_x, 14.0)), (700.0, false)));
        let bt_mid = controls.pose(790.0).scale_delta[0];
        assert!(bt_mid > 0.06 && bt_mid < 0.12);
        Ok(())
    }
}

fn hit_half_width(id: usize, battery: crate::battery::Pose) -> f64 {
    match id {
        0 => width(0) / 2.0,
        1 => f64::midpoint(width(1), battery.extra()) + 4.0,
        _ => 17.0,
    }
}

pub fn width(id: usize) -> f64 {
    if id == 1 { 38.0 } else { 30.0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpdatePose {
    shift: [f64; 5],
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
    pub scale: f64,
}

impl UpdatePose {
    pub fn hit(self, (x, y): (f64, f64)) -> bool {
        (self.x - x).abs() <= 16.0 && (self.y - y).abs() <= 16.0
    }
}

#[derive(Default)]
struct BadgeHover {
    hovered: bool,
    changed: Option<f64>,
    from: f64,
}

pub struct UpdateBadge {
    offset: f64,
    battery_spacing: f64,
    shift: [f64; 5],
    pub reduced: bool,
    pub installing: bool,
    pub pressed: bool,
    pub started: Option<f64>,
    exit_started: Option<f64>,
    hover: BadgeHover,
}

impl UpdateBadge {
    pub fn new(data: &NotchSettings) -> Self {
        // MainWindow.ControlCenter inserts a fixed grid column immediately
        // before the Bluetooth slot, even when the strip itself is collapsed.
        let offsets = control_offsets(data);
        let mut offset = 27.0;
        let mut extra = false;
        for key in order(data, List::Controls).iter().rev() {
            if key.eq_ignore_ascii_case("bluetooth") {
                offset += f64::from(offsets[0].is_some()) * width(0);
                break;
            }
            if let Some(id) = CONTROLS.iter().position(|k| k.eq_ignore_ascii_case(key))
                && offsets[id].is_some()
            {
                extra |= id == 1;
                offset += width(id);
            }
        }
        Self {
            offset,
            battery_spacing: f64::from(extra),
            shift: offsets.map(|mid| {
                if mid.is_some_and(|x| x >= offset) {
                    -30.0
                } else {
                    0.0
                }
            }),
            reduced: false,
            installing: false,
            pressed: false,
            started: Some(0.0),
            exit_started: None,
            hover: BadgeHover::default(),
        }
    }

    pub fn layout(&mut self, data: &NotchSettings) {
        let next = Self::new(data);
        self.shift = next.shift;
        self.offset = next.offset;
        self.battery_spacing = next.battery_spacing;
    }

    fn hover_progress(&self, now: f64) -> f64 {
        let to = f64::from(self.hover.hovered);
        let Some(changed) = self.hover.changed else {
            return to;
        };
        if self.reduced {
            return to;
        }
        let duration = if self.hover.hovered { 180.0 } else { 220.0 };
        let t = progress(now - changed, duration);
        let u = 1.0 - t;
        let eased = if self.hover.hovered {
            1.0 - u.powi(3) + 0.2 * u * (u * std::f64::consts::PI).sin()
        } else {
            1.0 - u * u
        };
        self.hover.from + (to - self.hover.from) * eased
    }

    pub fn hover(&mut self, value: bool, now: f64) -> bool {
        if self.hover.hovered == value {
            return false;
        }
        self.hover.from = self.hover_progress(now);
        self.hover.hovered = value;
        self.hover.changed = Some(now);
        true
    }

    pub fn hover_animating(&self, now: f64) -> bool {
        let duration = if self.hover.hovered { 180.0 } else { 220.0 };
        !self.reduced
            && self
                .hover
                .changed
                .is_some_and(|changed| now - changed < duration)
    }

    pub fn is_exiting(&self) -> bool {
        self.exit_started.is_some()
    }

    pub fn begin_exit(&mut self, now: f64) {
        self.exit_started.get_or_insert(now);
    }

    pub fn cancel_exit(&mut self) {
        self.exit_started = None;
    }

    pub fn exit_finished(&self, now: f64) -> bool {
        self.exit_started
            .is_some_and(|at| self.reduced || now - at >= 300.0)
    }

    pub fn start_or_defer(&mut self, now: f64, visible: bool) {
        self.exit_started = None;
        self.started = visible.then_some(if self.reduced { now - 400.0 } else { now });
    }

    pub fn ensure_started(&mut self, now: f64) {
        if self.started.is_none() {
            self.started = Some(if self.reduced { now - 400.0 } else { now });
        }
    }

    pub fn transition_animating(&self, now: f64) -> bool {
        !self.reduced
            && (self.started.is_some_and(|s| now - s < 400.0)
                || self.exit_started.is_some_and(|at| now - at < 300.0))
    }

    fn entrance_exit(&self, now: f64) -> (f64, f64) {
        let enter = if self.reduced {
            1.0
        } else {
            self.started
                .map_or(0.0, |s| 1.0 - (1.0 - progress(now - s, 400.0)).powi(3))
        };
        let exit = self.exit_started.map_or(1.0, |at| {
            if self.reduced {
                0.0
            } else {
                1.0 - progress(now - at, 300.0).powi(3)
            }
        });
        (enter, exit)
    }

    fn pulse(&self, now: f64) -> f64 {
        if self.installing {
            0.95
        } else if self.reduced {
            1.0
        } else if let Some(started) = self.started
            && now - started >= 400.0
        {
            0.75 + 0.25 * ((now - started - 400.0) * std::f64::consts::PI / 900.0).cos()
        } else {
            1.0
        }
    }

    pub fn sample(&self, frame: &mut Frame, now: f64) -> UpdatePose {
        for (delta, shift) in frame.controls.dx.iter_mut().zip(self.shift) {
            *delta += shift;
        }
        let usage = frame.page == NotchView::AiUsage;
        let (dx, alpha) = if usage {
            (frame.usage_x - 1.0, frame.usage_alpha)
        } else {
            (0.0, 1.0 - frame.tray_alpha)
        };
        let hover = self.hover_progress(now);
        let (enter, exit) = self.entrance_exit(now);
        UpdatePose {
            shift: self.shift,
            x: frame.width - self.offset - self.battery_spacing * frame.battery.extra() + dx,
            y: 14.0 + frame.update_y + f64::from(usage) - 4.0 * (1.0 - enter),
            alpha: frame.update_alpha * alpha * self.pulse(now) * 0.45 * enter * exit,
            scale: 1.0 + hover * 0.10,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Positions {
    pub dx: [f64; 5],
    pub hover: [f64; 5],
    pub press: [f64; 5],
    pub scale_delta: [f64; 5],
    pub settings_spin: f64,
    pub raised: Option<usize>,
}

fn hover_scale_target(id: usize) -> f64 {
    match id {
        1 => 0.10,
        4 => 0.18,
        _ => 0.12,
    }
}

fn hover_scale_duration(id: usize, entering: bool) -> f64 {
    match (id, entering) {
        (1, true) => 220.0,
        (2, true) => 240.0,
        (1 | 2, false) => 280.0,
        (4, true) => 360.0,
        (4, false) => 300.0,
        _ => 180.0,
    }
}

fn hover_scale_ease(id: usize, entering: bool, t: f64) -> f64 {
    match (id, entering) {
        (0, _) => spline(t, (0.23, 1.0), (0.32, 1.0)),
        (1, true) => back_out_amp(t, 0.40),
        (2 | 4, true) => back_out_amp(t, 0.32),
        (3, _) => t,
        (4, false) => back_out_amp(t, 0.18),
        (1 | 2, false) => exponential(t, 5.0),
        (_, true) => back_out_amp(t, 0.22),
        (_, false) => 1.0 - (1.0 - t).powi(2),
    }
}

fn network_press_delta(start: Option<f64>, now: f64) -> f64 {
    let Some(at) = start else {
        return 0.0;
    };
    let dt = now - at;
    if dt <= 0.0 || dt >= 240.0 {
        return 0.0;
    }
    let scale = if dt < 75.0 {
        let t = progress(dt, 75.0);
        mix(1.0, 0.90, 1.0 - (1.0 - t).powi(2))
    } else {
        0.90 + 0.10 * back_out_amp(progress(dt - 75.0, 165.0), 0.32)
    };
    scale - 1.0
}

#[derive(Clone, Copy, Default)]
struct IconHover {
    hovered: bool,
    reduced: bool,
    from_scale: f64,
    from_spin: f64,
    changed: Option<f64>,
}

impl IconHover {
    fn set(&mut self, id: usize, hovered: bool, (now, reduced): (f64, bool)) -> bool {
        if self.hovered == hovered && self.reduced == reduced {
            return false;
        }
        self.from_scale = self.scale_delta(id, now);
        self.from_spin = self.spin(now);
        self.hovered = hovered;
        self.reduced = reduced;
        self.changed = Some(now);
        true
    }

    fn scale_delta(self, id: usize, now: f64) -> f64 {
        if self.reduced {
            return 0.0;
        }
        let target = if self.hovered {
            hover_scale_target(id)
        } else {
            0.0
        };
        let Some(start) = self.changed else {
            return target;
        };
        let duration = hover_scale_duration(id, self.hovered);
        let t = progress(now - start, duration);
        if t >= 1.0 {
            return target;
        }
        mix(
            self.from_scale,
            target,
            hover_scale_ease(id, self.hovered, t),
        )
    }

    fn spin(self, now: f64) -> f64 {
        if self.reduced {
            return 0.0;
        }
        let target = if self.hovered { 87.0 } else { 0.0 };
        let Some(start) = self.changed else {
            return target;
        };
        let duration = if self.hovered { 520.0 } else { 360.0 };
        let t = progress(now - start, duration);
        if t >= 1.0 {
            return target;
        }
        mix(self.from_spin, target, exponential(t, 5.0))
    }

    fn animating(self, id: usize, now: f64) -> bool {
        if self.reduced {
            return false;
        }
        let duration = if id == 4 {
            if self.hovered { 520.0 } else { 360.0 }
        } else {
            hover_scale_duration(id, self.hovered)
        };
        self.changed.is_some_and(|start| now - start < duration)
    }
}

#[derive(PartialEq, Debug)]
pub enum Release {
    Bluetooth,
    Battery,
    Network,
    Display,
    Settings,
    Moved(String),
    Cancel,
}

const DRAG_THRESHOLD: f64 = 4.0;

struct Drag {
    update: Option<UpdatePose>,
    id: usize,
    anchor: f64,
    anchor_y: f64,
    entering_menu: bool,
    center: f64,
    start: f64,
    battery: crate::battery::Pose,
    slots: Vec<(usize, f64)>,
    initial: usize,
    target: usize,
    shift: Option<f64>,
}

impl Drag {
    fn width(&self, id: usize) -> f64 {
        width(id) + if id == 1 { self.battery.extra() } else { 0.0 }
    }

    fn moved_order(&self, data: &NotchSettings) -> String {
        let mut visible: Vec<_> = self.slots.iter().map(|&(i, _)| CONTROLS[i]).collect();
        let moved = visible.remove(self.initial);
        visible.insert(self.target, moved);
        let mut updated = order(data, List::Controls);
        let mut next = visible.iter();
        for key in &mut updated {
            if self
                .slots
                .iter()
                .any(|&(i, _)| key.eq_ignore_ascii_case(CONTROLS[i]))
                && let Some(value) = next.next()
            {
                (*value).clone_into(key);
            }
        }
        updated.join(",")
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Update constraints and anchor within one drag step"
    )]
    fn drag_to(&mut self, x: f64) -> Option<[f64; 5]> {
        let delta = x - self.anchor;
        if self.entering_menu
            || self.slots.len() < 2
            || (self.shift.is_none() && delta.abs() < DRAG_THRESHOLD)
        {
            return None;
        }
        let half = self.width(self.id) * 0.5;
        let (first, left) = self.slots[0];
        let (last, right) = self.slots[self.slots.len() - 1];
        let raw = self.start + delta;
        let first_move = self.shift.is_none();
        self.shift = Some(
            raw.clamp(
                left - self.width(first) * 0.5 + half,
                right + self.width(last) * 0.5 - half,
            ) - self.center,
        );
        let target = self
            .slots
            .iter()
            .filter(|&&(i, mid)| i != self.id && raw > mid)
            .count();
        if !first_move && target == self.target {
            return None;
        }
        self.target = target;
        let mut shifts = [0.0; 5];
        for (index, &(id, _)) in self.slots.iter().enumerate() {
            if index > self.initial && index <= target {
                shifts[id] = -self.width(self.id);
            } else if index < self.initial && index >= target {
                shifts[id] = self.width(self.id);
            }
        }
        Some(shifts)
    }
}

pub struct Controls {
    pub reduced: bool,
    drag: Option<Drag>,
    spring: SoftSpring,
    from: [f64; 5],
    target: [f64; 5],
    started: [Option<f64>; 5],
    hover_fades: [ValueTween; 5],
    icon_hovers: [IconHover; 5],
    network_press: Option<f64>,
    settings_press: PressBounce,
    duration: f64,
}

impl Controls {
    pub fn new() -> Result<Self, vnotch_core::VnCoreError> {
        Ok(Self {
            reduced: false,
            drag: None,
            spring: SoftSpring::with_damping(1.0)?,
            from: [0.0; 5],
            target: [0.0; 5],
            started: [None; 5],
            hover_fades: [ValueTween::snap(0.0, Curve::AppleOut); 5],
            icon_hovers: [IconHover::default(); 5],
            network_press: None,
            settings_press: PressBounce::default(),
            duration: 350.0,
        })
    }

    pub fn reset(&mut self) {
        self.drag = None;
        self.started = [None; 5];
        self.target = [0.0; 5];
        self.hover_fades = [ValueTween::snap(0.0, Curve::AppleOut); 5];
        self.icon_hovers = [IconHover::default(); 5];
    }

    pub fn cancel_drag(&mut self, now: f64) -> bool {
        let pose = self.pose(now);
        if self.drag.take().is_none() {
            return false;
        }
        self.from = pose.dx;
        self.started = if self.reduced {
            [None; 5]
        } else {
            [Some(now); 5]
        };
        self.duration = 350.0;
        self.target = [0.0; 5];
        true
    }

    pub fn hover(
        &mut self,
        (data, frame): (&NotchSettings, &Frame),
        point: Option<(f64, f64)>,
        (now, reduced): (f64, bool),
    ) -> bool {
        let active = if self.dragging() {
            None
        } else {
            point.and_then(|pt| Self::hit_id(data, frame, pt))
        };
        let duration = if reduced { 0.0 } else { 200.0 };
        let mut changed = false;
        for id in 0..5 {
            let over = active == Some(id);
            changed |= self.hover_fades[id].set(f64::from(over), now, duration);
            changed |= self.icon_hovers[id].set(id, over, (now, reduced));
        }
        changed
    }

    pub fn hit_control(data: &NotchSettings, frame: &Frame, pt: (f64, f64)) -> Option<usize> {
        Self::hit_id(data, frame, pt)
    }

    pub fn slot_center(data: &NotchSettings, frame: &Frame, id: usize) -> Option<(f64, f64)> {
        if frame.page == NotchView::Compact {
            return None;
        }
        if id == 4 && (frame.page == NotchView::Secondary || !frame.widget) {
            let offset = if frame.page == NotchView::Secondary {
                42.0
            } else {
                27.0
            };
            return data
                .show_settings_button
                .then_some((frame.width - offset, 14.0 + frame.settings_y));
        }
        if !frame.widget || frame.page == NotchView::Secondary {
            return None;
        }
        let usage = f64::from(frame.page == NotchView::AiUsage);
        let offset = frame.battery.offset(&control_offsets(data), id)?;
        let y = 14.0 + Self::vertical_offset(frame, id) + usage;
        Some((frame.width - offset - usage + frame.controls.dx[id], y))
    }

    pub fn trigger_press(&mut self, id: usize, now: f64, reduced: bool) {
        match id {
            2 => self.network_press = (!reduced).then_some(now),
            4 => self.settings_press.trigger(now, 0.84, reduced),
            _ => {}
        }
    }

    fn vertical_offset(frame: &Frame, id: usize) -> f64 {
        match id {
            2 => frame.network_y,
            4 => frame.settings_y,
            _ => frame.status_y,
        }
    }

    fn hit_id(data: &NotchSettings, frame: &Frame, (x, y): (f64, f64)) -> Option<usize> {
        if frame.page == NotchView::Compact || frame.update.is_some_and(|badge| badge.hit((x, y))) {
            return None;
        }
        if frame.page == NotchView::Secondary || !frame.widget {
            let (cx, cy) = Self::slot_center(data, frame, 4)?;
            let radius = if frame.page == NotchView::Secondary {
                14.0
            } else {
                17.0
            };
            return ((x - cx).abs() <= radius && (y - cy).abs() <= radius).then_some(4);
        }
        let usage = f64::from(frame.page == NotchView::AiUsage);
        let offsets = control_offsets(data);
        // Adjacent padded ActionBorders overlap. Use the closest visible slot.
        (0..offsets.len())
            .filter_map(|id| {
                let offset = frame.battery.offset(&offsets, id)?;
                let cx = frame.width - offset - usage + frame.controls.dx[id];
                let dy = Self::vertical_offset(frame, id);
                let half_height = if id == 0 { 13.0 } else { 17.0 };
                let distance = (x - cx).abs();
                (distance <= hit_half_width(id, frame.battery)
                    && (y - 14.0 - dy - usage).abs() <= half_height)
                    .then_some((id, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    pub fn battery_pose(&self, live: crate::battery::Pose) -> crate::battery::Pose {
        // Drag thresholds use the widths measured on mouse-down. Keep the
        // rendered slots aligned with them even when another icon is dragged.
        if let Some(drag) = &self.drag
            && (drag.battery.extra() - live.extra()).abs() > 0.01
        {
            return drag.battery;
        }
        live
    }

    pub fn pressed(&self) -> bool {
        self.drag.is_some()
    }

    pub fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.shift.is_some())
    }

    pub fn animating(&self, now: f64) -> bool {
        self.started
            .iter()
            .flatten()
            .any(|start| now - start < self.duration)
            || self.hover_fades.iter().any(|fade| fade.animating(now))
            || self
                .icon_hovers
                .iter()
                .enumerate()
                .any(|(id, hover)| hover.animating(id, now))
            || (!self.reduced && self.network_press.is_some_and(|at| now < at + 240.0))
            || self.settings_press.animating(now)
    }

    pub fn status_hit(data: &NotchSettings, frame: &Frame, point: (f64, f64), id: usize) -> bool {
        Self::hit_id(data, frame, point) == Some(id)
    }

    pub fn press(&mut self, data: &NotchSettings, frame: &Frame, (x, y): (f64, f64)) -> bool {
        if !frame.widget || matches!(frame.page, NotchView::Secondary | NotchView::Compact) {
            return false;
        }
        let Some(hit) = Self::hit_id(data, frame, (x, y)) else {
            return false;
        };
        let usage = f64::from(frame.page == NotchView::AiUsage);
        let slots = Self::slots(data, frame, usage);
        let Some(initial) = slots.iter().position(|&(id, _)| id == hit) else {
            return false;
        };
        let delta = frame.controls.dx[hit] - frame.update.map_or(0.0, |u| u.shift[hit]);
        let (id, center) = slots[initial];
        self.drag = Some(Drag {
            update: frame.update,
            id,
            center,
            anchor: x,
            anchor_y: y,
            entering_menu: false,
            start: center + delta,
            battery: frame.battery,
            slots,
            initial,
            target: initial,
            shift: None,
        });
        true
    }

    fn slots(data: &NotchSettings, frame: &Frame, usage: f64) -> Vec<(usize, f64)> {
        let offsets = control_offsets(data);
        let mut slots: Vec<_> = (0..offsets.len())
            .filter_map(|i| {
                frame.battery.offset(&offsets, i).map(|right| {
                    (
                        i,
                        frame.width - right - usage + frame.update.map_or(0.0, |u| u.shift[i]),
                    )
                })
            })
            .collect();
        slots.sort_by(|a, b| a.1.total_cmp(&b.1));
        slots
    }

    pub fn track_menu_motion(&mut self, (x, y): (f64, f64)) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        // Network and Display open on mouse-down. Keep the first gesture direction
        // even if the pointer later moves sideways across the open menu.
        let down = y - drag.anchor_y;
        if matches!(drag.id, 2 | 3)
            && drag.shift.is_none()
            && down >= DRAG_THRESHOLD
            && down >= (x - drag.anchor).abs()
        {
            drag.entering_menu = true;
        }
    }

    pub fn move_to(&mut self, x: f64, now: f64) {
        let before = self.pose(now);
        if let Some(next) = self.drag.as_mut().and_then(|drag| drag.drag_to(x)) {
            for (id, &shift) in next.iter().enumerate() {
                // A new boundary retargets only the neighbors that crossed it.
                if (self.target[id] - shift).abs() > 0.01 || self.duration > 350.0 {
                    self.from[id] = before.dx[id];
                    self.started[id] = (!self.reduced).then_some(now);
                }
            }
            self.duration = 350.0;
            self.target = next;
        }
    }

    pub fn pose(&self, now: f64) -> Positions {
        let mut press = [0.0; 5];
        press[2] = if self.reduced {
            0.0
        } else {
            network_press_delta(self.network_press, now)
        };
        press[4] = self.settings_press.scale(now, 1.0) - 1.0;
        let mut result = Positions {
            dx: self.target,
            hover: std::array::from_fn(|id| self.hover_fades[id].value(now)),
            press,
            scale_delta: std::array::from_fn(|id| self.icon_hovers[id].scale_delta(id, now)),
            settings_spin: self.icon_hovers[4].spin(now),
            raised: None,
        };
        for (id, &start) in self.started.iter().enumerate() {
            if let Some(start) = start
                && now - start < self.duration
            {
                let t = self.spring.ease_out(progress(now - start, self.duration));
                result.dx[id] = mix(self.from[id], self.target[id], t);
            }
        }
        if let Some(drag) = &self.drag
            && let Some(shift) = drag.shift
        {
            result.raised = Some(drag.id);
            result.dx[drag.id] = shift;
        }
        result
    }

    fn click_release(drag: &Drag, pointer: Option<f64>) -> Release {
        let Some(x) = pointer else {
            return Release::Cancel;
        };
        if !drag.entering_menu && (x - drag.start).abs() > hit_half_width(drag.id, drag.battery) {
            return Release::Cancel;
        }
        match drag.id {
            0 => Release::Bluetooth,
            1 => Release::Battery,
            2 => Release::Network,
            3 => Release::Display,
            4 => Release::Settings,
            _ => Release::Cancel,
        }
    }

    pub fn release(&mut self, data: &NotchSettings, now: f64, pointer: Option<f64>) -> Release {
        if let Some(x) = pointer
            && self.drag.as_ref().is_some_and(|drag| drag.shift.is_some())
        {
            // A coalesced WM_MOUSEMOVE can lag behind the final button-up coordinates.
            self.move_to(x, now);
        }
        let pose = self.pose(now);
        let Some(drag) = self.drag.take() else {
            return Release::Cancel;
        };
        if drag.shift.is_none() {
            return Self::click_release(&drag, pointer);
        }
        self.from = pose.dx;
        self.started = if self.reduced {
            [None; 5]
        } else {
            [Some(now); 5]
        };
        self.duration = 350.0;
        self.target = [0.0; 5];
        if pointer.is_none() || drag.initial == drag.target {
            return Release::Cancel;
        }
        // ApplyControlCenterLayout uses 360 ms for the grid change after a drop.
        self.duration = 360.0;
        let order = drag.moved_order(data);
        self.rebase(data, &order, &drag);
        Release::Moved(order)
    }

    pub fn retarget_order(
        &mut self,
        (old_data, next_data): (&NotchSettings, &NotchSettings),
        (battery, has_update): (crate::battery::Pose, bool),
        now: f64,
    ) {
        let pose = self.pose(now);
        self.drag = None;
        self.hover_fades = [ValueTween::snap(0.0, Curve::AppleOut); 5];
        self.icon_hovers = [IconHover::default(); 5];
        self.target = [0.0; 5];
        if self.reduced {
            self.from = [0.0; 5];
            self.started = [None; 5];
            return;
        }
        self.from = pose.dx;
        let old_shift = has_update.then(|| UpdateBadge::new(old_data).shift);
        self.rebase_offsets((old_data, next_data), battery, old_shift);
        self.duration = 360.0;
        self.started = self.from.map(|delta| (delta.abs() > 0.01).then_some(now));
    }

    fn rebase(&mut self, data: &NotchSettings, order: &str, drag: &Drag) {
        let mut next = data.clone_clean();
        order.clone_into(&mut next.control_center_order);
        self.rebase_offsets((data, &next), drag.battery, drag.update.map(|u| u.shift));
    }

    fn rebase_offsets(
        &mut self,
        (old_data, next_data): (&NotchSettings, &NotchSettings),
        battery: crate::battery::Pose,
        old_update: Option<[f64; 5]>,
    ) {
        // Preserve visual positions while the grid adopts the new slot widths.
        let before = control_offsets(old_data);
        let after = control_offsets(next_data);
        let update = old_update.map(|old| (old, UpdateBadge::new(next_data).shift));
        for (i, from) in self.from.iter_mut().enumerate() {
            if let (Some(old), Some(new)) = (battery.offset(&before, i), battery.offset(&after, i))
            {
                *from += new - old;
                if let Some((old_shift, new_shift)) = update {
                    *from += old_shift[i] - new_shift[i];
                }
            }
        }
    }
}
