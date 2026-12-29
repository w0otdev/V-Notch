//! `FluidMenuSurface` and `MainWindow.StatusMenuMotion` share these springs across popups.
use crate::canvas::{Canvas, Color, Rect, WHITE, pixel_bound, tint};
use crate::changelog::{Axis, Wave};
use crate::power_view::{LEFT, TOP, shell};
use image::RgbaImage;
use std::time::Duration;
use vnotch_core::foundation::arena::TypedArena;
use vnotch_core::foundation::math::{
    MenuNavStepInput, MenuSurfaceMotionState, NavHoverSpringState, NavHoverStepInput,
    NavPillSpringState, step_menu_highlight, step_menu_surface, step_nav_hover,
};

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn scrollbar_uses_viewport_for_pages_and_thumb_travel_for_drag() {
        let bar = Scrollbar::new((240.0, 60.0), (220.0, 440.0), 0.0).unwrap();
        assert_eq!(bar.press(61.0), ScrollPress::Move(-16.0));
        assert_eq!(bar.press(240.0), ScrollPress::Move(220.0));
        let ScrollPress::Grip(grip) = bar.press(105.0) else {
            panic!("thumb")
        };
        assert!(bar.drag(grip, 105.0).abs() < 1e-6);
        assert!((bar.drag(grip, 105.0 + 110.0 - SCROLL) - 220.0).abs() < 1e-6);
        assert!(Scrollbar::new((240.0, 60.0), (220.0, 220.0), 0.0).is_none());
    }

    #[test]
    fn interrupted_hover_keeps_velocity_and_keyboard_snaps() {
        let mut pill = Highlight::default();
        pill.select(Some((42.0, 34.0)), false);
        assert_eq!(pill.shape.top, 42.0);
        pill.advance(0.03, false);
        assert!(pill.fade.opacity > 0.0 && pill.fade.opacity < 1.0);
        pill.select(Some((150.0, 34.0)), false);
        pill.advance(0.03, false);
        let during = pill.shape;
        assert!(during.bottom - during.top > 34.0);
        pill.select(Some((42.0, 34.0)), false);
        assert_eq!(pill.shape, during);
        pill.select(Some((85.0, 28.0)), true);
        assert!(!pill.moving);
        assert_eq!((pill.shape.top, pill.shape.bottom), (85.0, 113.0));
        assert_eq!(pill.fade.opacity, 1.0);
        pill.select(None, false);
        for _ in 0..60 {
            pill.advance(1.0 / 60.0, false);
        }
        assert_eq!(pill.fade.opacity, 0.0);
        assert!(!pill.moving);
    }

    #[test]
    fn tween_and_press_retarget_smoothly_and_settle_to_idle() {
        let mut press = PressState::default();
        assert!(!press.moving());
        assert_eq!(press.pose(1_u8), (1.0, 1.0));
        press.set(Some(1_u8), (0.96, 0.72));
        assert!(press.moving());
        press.advance(0.04, false);
        let (mid_scale, mid_alpha) = press.pose(1_u8);
        assert!(mid_scale > 0.96 && mid_scale < 1.0);
        assert!(mid_alpha > 0.72 && mid_alpha < 1.0);
        assert_eq!(press.pose(2_u8), (1.0, 1.0));
        press.set(None, (0.96, 0.72));
        assert_eq!(press.pose(1_u8), (mid_scale, mid_alpha));
        for _ in 0..20 {
            press.advance(0.016, false);
        }
        assert!(!press.moving());
        assert_eq!(press.pose(1_u8), (1.0, 1.0));
    }

    fn test_canvas<'a>(
        image: &'a mut image::RgbaImage,
        font: &'a mut crate::text::Font,
        origin: (f64, f64),
        scale: f64,
    ) -> Canvas<'a> {
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        Canvas {
            target: crate::canvas::Target {
                clip,
                image,
                origin,
                scale,
                opacity: 1.0,
            },
            font,
        }
    }

    #[test]
    fn glass_pill_and_curved_rim_modify_zero_pixels_outside_rounded_corners() -> crate::Result<()> {
        let mut font = crate::text::Font::new(96)?;
        let bg = [12_u8, 14, 18, 255];
        for dpi in [96_u32, 120, 144, 192] {
            let scale = f64::from(dpi) / 96.0;
            let mut image = image::RgbaImage::from_pixel(240, 120, image::Rgba(bg));
            let rect = [4.0, 4.0, 72.0, 28.0];
            {
                let mut canvas = test_canvas(&mut image, &mut font, (10.0, 10.0), scale);
                draw_glass_pill(&mut canvas, rect, 14.0, ([52; 3], 1.0));
                draw_curved_rim(&mut canvas, rect, (14.0, 1.0), (WHITE, 0.25));
            }
            let bounds = physical_bounds(rect, (10.0, 10.0), scale);
            let rad = 14.0 * scale;
            for (px, py, pixel) in image.enumerate_pixels() {
                let dist = rounded_sdf((f64::from(px) + 0.5, f64::from(py) + 0.5), bounds, rad);
                if dist > 0.55 {
                    assert_eq!(pixel.0, bg, "bleed at dpi={dpi} ({px},{py}) dist={dist}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn aa_chevron_is_symmetric_and_renders_smooth_coverage() -> crate::Result<()> {
        let mut font = crate::text::Font::new(144)?;
        let mut image = image::RgbaImage::from_pixel(48, 48, image::Rgba([0, 0, 0, 255]));
        {
            let mut canvas = test_canvas(&mut image, &mut font, (0.0, 0.0), 1.5);
            draw_aa_chevron(&mut canvas, (16.0, 16.0), (7.0, 1.3, 0.0), [200; 3]);
        }
        let mut partial = 0_u32;
        for row in 0..48 {
            for col in 0..24 {
                let left = image.get_pixel(col, row)[0];
                let right = image.get_pixel(47 - col, row)[0];
                assert_eq!(left, right, "asymmetry at ({col},{row})");
                if left > 0 && left < 195 {
                    partial += 1;
                }
            }
        }
        assert!(partial > 6, "expected anti-aliased edge pixels");
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_highlight_and_height_immediately() {
        let mut pill = Highlight::default();
        pill.select(Some((20.0, 34.0)), false);
        assert!(pill.moving);
        pill.advance(0.016, true);
        assert!(!pill.moving);
        assert_eq!(pill.fade.opacity, 1.0);
        pill.select(None, false);
        assert!(pill.moving);
        pill.advance(0.016, true);
        assert!(!pill.moving);
        assert_eq!(pill.fade.opacity, 0.0);
        let mut height = PanelHeight::default();
        assert_eq!(height.resolve(120.0), 120.0);
        assert_eq!(height.resolve(200.0), 120.0);
        assert!(height.moving());
        assert!(height.advance(0.016, true));
        assert!(!height.moving());
        assert_eq!(height.resolve(200.0), 200.0);
    }

    #[test]
    fn status_handoff_morphs_2d_rect_preserves_velocity_and_runs_vertical_wave() {
        let outgoing = RgbaImage::from_pixel(120, 80, Rgba([160, 120, 90, 255]));
        let mut morph = StatusMenuMorph::default();
        let ctx = SwitchContext {
            target: [240.0, 52.0, 200.0, 140.0],
            scale: 1.0,
            now_ms: 100.0,
            flags: SWITCH_BLUR,
        };
        morph.start(
            &StatusMenuHandoff {
                outgoing_snapshot: outgoing.clone(),
                forward: true,
                rect: [120.0, 44.0, 120.0, 80.0],
                velocity: [40.0, -10.0, 15.0, 25.0],
                pose: resting_surface(),
            },
            ctx,
        );
        assert!(morph.moving());
        assert_eq!(morph.velocity(), [40.0, -10.0, 15.0, 25.0]);
        assert!(!morph.advance(0.05, false));
        let (dx, dy) = morph.offset();
        let (cur_w, cur_h) = morph.current_size((200.0, 140.0));
        assert!(dx < 0.0 && dx > -120.0 && dy.abs() < 20.0);
        assert!(cur_w > 120.0 && cur_w < 200.0 && cur_h > 80.0 && cur_h < 140.0);
        let src = RgbaImage::from_pixel(248, 184, Rgba([20, 40, 60, 255]));
        let composed_size = morph
            .compose(&src, (200.0, 140.0), 1.0)
            .unwrap()
            .dimensions();
        assert_ne!(composed_size, src.dimensions());
        assert_eq!(morph.presented(&src).dimensions(), composed_size);
        assert!(morph.advance(0.016, true));
        assert_eq!(morph.presented(&src).dimensions(), src.dimensions());
        assert!(!morph.moving());
        assert_eq!(morph.offset(), (0.0, 0.0));
        assert_eq!(morph.current_size((200.0, 140.0)), (200.0, 140.0));
    }

    #[test]
    fn press_state_uses_140ms_opacity_180ms_scale_release_and_reduced_80ms_fade() {
        let mut press = PressState::default();
        press.set(Some(1_u8), (0.985, 0.70));
        press.advance(0.080, false);
        let (down_s, down_a) = press.pose(1_u8);
        assert!((down_s - 0.985).abs() < 1e-6);
        assert!(down_a > 0.70 && down_a < 1.0);
        press.advance(0.060, false);
        assert!((press.pose(1_u8).1 - 0.70).abs() < 1e-6);
        press.set(None, (0.985, 0.70));
        press.advance(0.150, false);
        assert!(press.pose(1_u8).0 < 1.0 && (press.pose(1_u8).1 - 1.0).abs() < 1e-6);
        press.advance(0.030, false);
        assert!(!press.moving());
        let mut reduced = PressState::default();
        reduced.set(Some(2_u8), (0.985, 0.70));
        reduced.advance(0.040, true);
        let (red_s, red_a) = reduced.pose(2_u8);
        assert!((red_s - 1.0).abs() < 1e-6 && red_a > 0.70 && red_a < 1.0);
        reduced.advance(0.040, true);
        assert!(!reduced.moving() && (reduced.pose(2_u8).1 - 0.70).abs() < 1e-6);
    }

    #[test]
    fn settings_hover_moves_without_stretching_across_distant_rows() {
        let mut hover = Highlight::settings_hover();
        hover.select(Some((12.0, 34.0)), true);
        hover.select(Some((320.0, 34.0)), false);
        hover.advance(0.016, false);
        assert!((12.0..320.0).contains(&hover.shape.top));
        assert!((hover.shape.bottom - hover.shape.top - 34.0).abs() < 1e-6);
        assert_eq!(hover.shape.width_scale, 1.0);
    }

    #[test]
    fn highlight_latch_keeps_pill_across_gaps_and_releases_on_leave() {
        let mut pill = Highlight::default();
        pill.select(Some((42.0, 34.0)), false);
        for _ in 0..6 {
            pill.advance(0.08, false);
        }
        assert!(pill.visible && (pill.fade.opacity - 1.0).abs() < 1e-6);
        assert!(!pill.set_latch(true));
        pill.select(None, false);
        assert!(pill.visible && !pill.moving);
        assert!(pill.set_latch(false));
        pill.select(None, false);
        assert!(!pill.visible && pill.moving);
        assert!(in_menu_surface((LEFT + 10.0, TOP + 10.0), (200.0, 120.0)));
        assert!(!in_menu_surface((LEFT - 2.0, TOP + 10.0), (200.0, 120.0)));
    }

    #[test]
    fn status_handoff_preserves_unclamped_displacement_and_stops_wave_on_height_growth() {
        let mut morph = StatusMenuMorph::default();
        let mut live_pose = resting_surface();
        (live_pose.x, live_pose.y, live_pose.opacity) = (-12.0, -3.0, 0.5);
        let handoff = StatusMenuHandoff {
            outgoing_snapshot: RgbaImage::from_pixel(120, 80, Rgba([160, 120, 90, 255])),
            forward: true,
            rect: [100.0, 49.0, 120.0, 80.0],
            velocity: [0.0; 4],
            pose: live_pose,
        };
        let ctx = SwitchContext {
            target: [900.0, 52.0, 200.0, 140.0],
            scale: 1.0,
            now_ms: 100.0,
            flags: SWITCH_BLUR,
        };
        morph.start(&handoff, ctx);
        assert!((morph.offset().0 - (-788.0)).abs() < 1e-6 && morph.offset().1.abs() < 1e-6);
        assert!(morph.wave.active());
        let before_h = morph.current_size((200.0, 140.0)).1;
        morph.retarget_size((200.0, 260.0));
        assert!((morph.current_size((200.0, 260.0)).1 - before_h).abs() < 1e-6);
        let taller = RgbaImage::from_pixel(248, 304, Rgba([40, 180, 90, 255]));
        assert!(morph.compose(&taller, (200.0, 260.0), 1.0).is_some());
        assert!(!morph.wave.active());
    }

    #[test]
    fn panel_height_bypass_avoids_stacking_second_spring_during_morph() {
        let mut height = PanelHeight::default();
        assert!((height.resolve(120.0) - 120.0).abs() < 1e-6);
        height.set_bypass(true);
        assert!((height.resolve(260.0) - 260.0).abs() < 1e-6);
        assert!(!height.moving());
        height.set_bypass(false);
        assert!((height.resolve(260.0) - 260.0).abs() < 1e-6);
        assert!(!height.moving());
    }

    #[test]
    fn checked_fades_snap_initially_and_animate_multiple_rows_independently() {
        let mut fades = CheckedFades::default();
        let first = stable_key(1, "Wi-Fi");
        let second = stable_key(1, "Cloudflare");
        fades.sync([(first, true), (second, false)].into_iter(), 0.180);
        assert!(!fades.moving());
        assert_eq!(fades.value(first, true), 1.0);
        assert_eq!(fades.value(second, false), 0.0);
        fades.sync([(first, false), (second, true)].into_iter(), 0.180);
        assert!(fades.moving());
        fades.advance(0.090, false);
        assert!(fades.value(first, false) > 0.0 && fades.value(first, false) < 1.0);
        assert!(fades.value(second, true) > 0.0 && fades.value(second, true) < 1.0);
        fades.advance(0.016, true);
        assert!(!fades.moving());
        assert_eq!(fades.value(first, false), 0.0);
        assert_eq!(fades.value(second, true), 1.0);
    }

    #[test]
    fn hover_map_flat_storage_tracks_transitions_retargets_snaps_and_prunes_settled() {
        let mut hover = HoverMap::<u8>::default();
        assert!(!hover.moving());
        assert_eq!(hover.value(1), 0.0);

        hover.select(Some(1), 0.160);
        assert!(hover.moving());
        hover.advance(0.080, false);
        let mid_first = hover.value(1);
        assert!(mid_first > 0.0 && mid_first < 1.0);
        assert_eq!(hover.value(2), 0.0);

        // Switching targets mid-transition animates both entries in the flat contiguous Vec.
        hover.select(Some(2), 0.160);
        assert_eq!(hover.items.len(), 2);
        hover.advance(0.080, false);
        let falling = hover.value(1);
        let rising = hover.value(2);
        assert!(falling > 0.0 && falling < mid_first);
        assert!(rising > 0.0 && rising < 1.0);

        // Re-selecting an active entry updates in place without creating duplicates.
        hover.select(Some(1), 0.160);
        assert_eq!(hover.items.len(), 2);

        // Settling prunes zero-opacity entries cleanly via flat swap-remove.
        for _ in 0..20 {
            hover.advance(0.016, false);
        }
        assert!(!hover.moving());
        assert_eq!(hover.items.len(), 1);
        assert!((hover.value(1) - 1.0).abs() < 1e-6);
        assert_eq!(hover.value(2), 0.0);

        // Reduced motion immediately settles and prunes cleared selection.
        hover.select(None, 0.160);
        hover.advance(0.016, true);
        assert!(!hover.moving());
        assert!(hover.items.is_empty());
        assert_eq!(hover.value(1), 0.0);

        // Snap replaces state without motion.
        hover.snap(Some(3));
        assert!(!hover.moving());
        assert_eq!(hover.items.len(), 1);
        assert_eq!(hover.value(3), 1.0);
        hover.snap(None);
        assert!(hover.items.is_empty());
    }

    #[test]
    fn checked_fades_reuses_flat_seen_arena_with_zero_steady_state_reallocations() {
        let mut fades = CheckedFades::default();
        let keys: [u64; 8] = std::array::from_fn(|i| stable_key(2, &format!("row-{i}")));
        let mut reallocs_after_warmup = 0_u64;
        for frame in 0..100_u32 {
            let iter = keys
                .iter()
                .enumerate()
                .map(|(idx, &key)| (key, (frame as usize + idx).is_multiple_of(2)));
            fades.sync(iter, 0.180);
            fades.advance(0.016, false);
            if frame == 1 {
                reallocs_after_warmup = fades.seen.reallocations();
            }
        }
        assert_eq!(fades.seen.frames_reset(), 100);
        assert_eq!(fades.seen.reallocations() - reallocs_after_warmup, 0);
    }

    #[test]
    fn with_scale_updates_font_scale_and_restores_canvas() -> crate::Result<()> {
        let mut font = crate::text::Font::menu(120, crate::text::Weight::Medium)?;
        let mut img = image::RgbaImage::new(160, 80);
        let mut canvas = Canvas {
            target: crate::canvas::Target {
                clip: crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 160,
                    bottom: 80,
                },
                image: &mut img,
                origin: (10.0, 20.0),
                scale: 1.25,
                opacity: 1.0,
            },
            font: &mut font,
        };
        with_scale(&mut canvas, (50.0, 30.0), 0.96, |scaled| {
            let expected = 1.25 * 0.96;
            assert!((scaled.target.scale - expected).abs() < 1e-6);
            assert!((scaled.font.scale() - scaled.target.scale).abs() < 1e-5);
        });
        assert!((canvas.target.scale - 1.25).abs() < 1e-6);
        assert!((canvas.font.scale() - 1.25).abs() < 1e-5);
        assert_eq!(canvas.target.origin, (10.0, 20.0));
        Ok(())
    }

    #[test]
    fn span_optimized_glass_pill_and_curved_rim_match_scalar_bit_for_bit() -> crate::Result<()> {
        let rect = [12.0, 10.0, 110.0, 34.0];
        let mut font = crate::text::Font::new(120)?;
        for opacity in [0.65, 1.0] {
            let mut fast = image::RgbaImage::from_fn(200, 80, |x, y| {
                Rgba([
                    u8::try_from((x * 3) % 256).unwrap_or(0),
                    u8::try_from((y * 5) % 256).unwrap_or(0),
                    24,
                    255,
                ])
            });
            let mut reference = fast.clone();
            let mut fast_canvas = test_canvas(&mut fast, &mut font, (4.0, 3.0), 1.25);
            fast_canvas.target.opacity = opacity;
            draw_glass_pill(&mut fast_canvas, rect, 12.0, ([28, 34, 42], 0.85));
            draw_curved_rim(&mut fast_canvas, rect, (12.0, 1.2), (WHITE, 0.7));

            let mut ref_canvas = test_canvas(&mut reference, &mut font, (4.0, 3.0), 1.25);
            ref_canvas.target.opacity = opacity;
            let bounds = physical_bounds(rect, ref_canvas.target.origin, 1.25);
            let ([x0, y0, x1, y1], _) = clipped_span(&ref_canvas, bounds);
            let rad = 1.25 * 12.0;
            let span_y = (bounds[3] - bounds[1]).max(1.0);
            for row in y0..y1 {
                let py = f64::from(row) + 0.5;
                let frac = ((py - bounds[1]) / span_y).clamp(0.0, 1.0);
                let surface = glass_surface_color([28, 34, 42], frac);
                let rim_a = glass_rim_alpha(frac) * 0.85;
                for col in x0..x1 {
                    let dist = rounded_sdf((f64::from(col) + 0.5, py), bounds, rad);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    if outer > 0.0 {
                        ref_canvas.target.blend((col, row), surface, outer);
                        let ring = (outer - (0.5 - (dist + 1.25)).clamp(0.0, 1.0)).max(0.0);
                        if ring > 0.0 && rim_a > 0.0 {
                            ref_canvas.target.blend((col, row), WHITE, ring * rim_a);
                        }
                    }
                }
            }
            for row in y0..y1 {
                let py = f64::from(row) + 0.5;
                for col in x0..x1 {
                    let dist = rounded_sdf((f64::from(col) + 0.5, py), bounds, rad);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    if outer > 0.0 {
                        let inner = (0.5 - (dist + 1.2 * 1.25)).clamp(0.0, 1.0);
                        let ring = (outer - inner).max(0.0);
                        if ring > 0.0 {
                            ref_canvas.target.blend((col, row), WHITE, ring * 0.7);
                        }
                    }
                }
            }
            assert_eq!(fast, reference, "mismatch at opacity={opacity}");
        }
        Ok(())
    }
}

pub fn in_menu_surface((x, y): (f64, f64), (width, height): (f64, f64)) -> bool {
    (LEFT..LEFT + width).contains(&x) && (TOP..TOP + height).contains(&y)
}

enum HighlightStyle {
    Menu,
    Settings,
}

pub struct Highlight {
    style: HighlightStyle,
    shape: NavPillSpringState,
    fade: NavHoverSpringState,
    target: (f64, f64),
    visible: bool,
    latched: bool,
    pub moving: bool,
}

impl Default for Highlight {
    fn default() -> Self {
        Self {
            style: HighlightStyle::Menu,
            shape: NavPillSpringState {
                top: 0.0,
                bottom: 32.0,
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
            target: (0.0, 32.0),
            visible: false,
            latched: false,
            moving: false,
        }
    }
}

impl Highlight {
    pub fn settings_hover() -> Self {
        Self {
            style: HighlightStyle::Settings,
            ..Self::default()
        }
    }

    pub fn set_latch(&mut self, latched: bool) -> bool {
        let changed = self.latched != latched;
        self.latched = latched;
        changed && !latched && self.visible
    }

    pub fn select(&mut self, row: Option<(f64, f64)>, snap: bool) {
        if row.is_none() && self.latched && !snap {
            return;
        }
        if row.is_none() && snap {
            self.latched = false;
        }
        if !snap && self.visible.then_some(self.target) == row {
            return;
        }
        self.visible = row.is_some();
        if let Some(target) = row {
            self.target = target;
        }
        self.step(0.0, snap);
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        if self.moving {
            self.step(seconds, reduced);
        }
    }

    fn step(&mut self, elapsed_seconds: f64, snap: bool) {
        if matches!(self.style, HighlightStyle::Settings) {
            self.step_settings(elapsed_seconds, snap);
            return;
        }
        let hidden = !self.moving && self.fade.opacity == 0.0;
        let (_, shape_done) = step_menu_highlight(
            &mut self.shape,
            MenuNavStepInput {
                target_y: self.target.0,
                item_height: self.target.1,
                elapsed_seconds,
                reduced_motion: snap || hidden,
            },
        );
        let fade_done = step_nav_hover(
            &mut self.fade,
            NavHoverStepInput {
                target_y: 0.0,
                visible: self.visible,
                selected: false,
                elapsed_seconds,
                reduced_motion: snap,
            },
        );
        self.moving = !(shape_done && fade_done);
    }
    fn step_settings(&mut self, elapsed_seconds: f64, snap: bool) {
        if !self.moving && self.fade.opacity == 0.0 {
            self.fade.y = self.target.0;
            self.fade.y_velocity = 0.0;
        }
        self.moving = !step_nav_hover(
            &mut self.fade,
            NavHoverStepInput {
                target_y: self.target.0,
                visible: self.visible,
                selected: false,
                elapsed_seconds,
                reduced_motion: snap,
            },
        );
        self.shape.top = self.fade.y;
        self.shape.bottom = self.fade.y + self.target.1;
    }

    pub fn draw(&self, canvas: &mut Canvas<'_>, width: f64, scroll: f64) {
        if self.fade.opacity <= 0.0 {
            return;
        }
        let shape = self.shape;
        let w = (width - 12.0) * shape.width_scale;
        let y = TOP + 6.0 + shape.top - scroll;
        let alpha = canvas.target.opacity;
        canvas.target.opacity *= self.fade.opacity * 76.0 / 255.0;
        canvas.fill(
            [(width - w) / 2.0, y, w, shape.bottom - shape.top],
            8.0,
            [218, 220, 227],
        );
        canvas.target.opacity = alpha;
    }
}

pub struct PanelHeight {
    pub target: f64,
    pub motion: MenuSurfaceMotionState,
    bypass: bool,
}

impl Default for PanelHeight {
    fn default() -> Self {
        Self {
            target: 0.0,
            motion: resting_surface(),
            bypass: false,
        }
    }
}

impl PanelHeight {
    pub fn snap(&mut self) {
        self.target = 0.0;
        self.motion = resting_surface();
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
        if bypass {
            self.motion = resting_surface();
        }
    }

    pub fn resolve(&mut self, target: f64) -> f64 {
        if self.bypass {
            self.target = target;
            self.motion = resting_surface();
            return target.max(1.0);
        }
        if self.target > 0.0 {
            self.motion.y += self.target - target;
        }
        self.target = target;
        (target + self.motion.y).max(1.0)
    }

    pub fn moving(&self) -> bool {
        self.motion.y.abs() > f64::EPSILON || self.motion.y_velocity.abs() > f64::EPSILON
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) -> bool {
        step_menu_surface(&mut self.motion, seconds, reduced)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f64,
    target: f64,
    elapsed: f64,
    duration: f64,
}

impl Default for Tween {
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl Tween {
    pub fn new(value: f64) -> Self {
        Self {
            from: value,
            target: value,
            elapsed: 0.0,
            duration: 0.0,
        }
    }

    pub fn snap(&mut self, value: f64) {
        self.from = value;
        self.target = value;
        self.elapsed = 0.0;
        self.duration = 0.0;
    }

    pub fn set(&mut self, target: f64, duration: f64) {
        self.retarget(self.value(), target, duration);
    }

    pub fn set_cubic(&mut self, target: f64, duration: f64) {
        self.retarget(self.value_cubic(), target, duration);
    }

    fn retarget(&mut self, current: f64, target: f64, duration: f64) {
        if (target - self.target).abs() <= 1e-6 {
            return;
        }
        if duration <= 0.0 {
            self.snap(target);
            return;
        }
        self.from = current;
        self.target = target;
        self.elapsed = 0.0;
        self.duration = duration;
    }

    pub fn advance(&mut self, seconds: f64) {
        if self.moving() {
            self.elapsed = (self.elapsed + seconds.max(0.0)).min(self.duration);
        }
    }

    pub fn advance_opacity(&mut self, seconds: f64, reduced: bool) {
        let dt = if reduced {
            seconds * (0.140 / 0.080)
        } else {
            seconds
        };
        self.advance(dt);
    }

    pub fn moving(&self) -> bool {
        self.duration > 0.0 && self.elapsed < self.duration
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn value(&self) -> f64 {
        if !self.moving() {
            return self.target;
        }
        let fraction = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let eased = crate::motion::spline(fraction, (0.23, 1.0), (0.32, 1.0));
        self.from + (self.target - self.from) * eased
    }

    pub fn value_cubic(&self) -> f64 {
        if !self.moving() {
            return self.target;
        }
        let fraction = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - fraction).powi(3);
        self.from + (self.target - self.from) * eased
    }
}

pub struct PressState<K> {
    active: Option<K>,
    pressed: Option<K>,
    scale: Tween,
    opacity: Tween,
}

impl<K> Default for PressState<K> {
    fn default() -> Self {
        Self {
            active: None,
            pressed: None,
            scale: Tween::new(1.0),
            opacity: Tween::new(1.0),
        }
    }
}

impl<K: Copy + Eq> PressState<K> {
    pub fn set(&mut self, item: Option<K>, (down_scale, down_opacity): (f64, f64)) {
        if self.pressed == item {
            return;
        }
        self.pressed = item;
        if item.is_some() {
            self.active = item;
            self.scale.set(down_scale, 0.080);
            self.opacity.set(down_opacity, 0.140);
        } else {
            self.scale.set(1.0, 0.180);
            self.opacity.set(1.0, 0.140);
        }
    }

    pub fn snap_clear(&mut self) {
        self.active = None;
        self.pressed = None;
        self.scale.snap(1.0);
        self.opacity.snap(1.0);
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        if reduced {
            self.scale.snap(1.0);
            self.opacity.advance_opacity(seconds, true);
        } else {
            self.scale.advance(seconds);
            self.opacity.advance(seconds);
        }
        if self.pressed.is_none() && !self.moving() {
            self.active = None;
        }
    }

    pub fn moving(&self) -> bool {
        self.scale.moving() || self.opacity.moving()
    }

    pub fn pose(&self, key: K) -> (f64, f64) {
        if self.active == Some(key) {
            (self.scale.value(), self.opacity.value())
        } else {
            (1.0, 1.0)
        }
    }
}

pub struct HoverMap<K> {
    items: Vec<(K, Tween)>,
    current: Option<K>,
}

impl<K> Default for HoverMap<K> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            current: None,
        }
    }
}

impl<K: Copy + Eq> HoverMap<K> {
    pub fn select(&mut self, item: Option<K>, duration: f64) {
        if self.current == item {
            return;
        }
        self.current = item;
        let mut found = false;
        for (key, tween) in &mut self.items {
            let matched = Some(*key) == item;
            found |= matched;
            tween.set(f64::from(matched), duration);
        }
        if let Some(key) = item
            && !found
        {
            let mut tween = Tween::new(0.0);
            tween.set(1.0, duration);
            self.items.push((key, tween));
        }
    }

    pub fn snap(&mut self, item: Option<K>) {
        self.current = item;
        self.items.clear();
        if let Some(key) = item {
            self.items.push((key, Tween::new(1.0)));
        }
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        let mut index = 0;
        while index < self.items.len() {
            let tween = &mut self.items[index].1;
            if reduced {
                tween.snap(tween.target());
            } else {
                tween.advance(seconds);
            }
            if tween.moving() || tween.value() > 1e-5 {
                index += 1;
            } else {
                let _ = self.items.swap_remove(index);
            }
        }
    }

    pub fn moving(&self) -> bool {
        self.items.iter().any(|(_, tween)| tween.moving())
    }

    pub fn value(&self, key: K) -> f64 {
        self.items
            .iter()
            .find(|(existing, _)| *existing == key)
            .map_or(0.0, |(_, tween)| tween.value())
    }
}

pub fn with_scale<R>(
    canvas: &mut Canvas<'_>,
    (cx, cy): (f64, f64),
    zoom: f64,
    draw: impl FnOnce(&mut Canvas<'_>) -> R,
) -> R {
    if (zoom - 1.0).abs() <= 1e-5 {
        return draw(canvas);
    }
    let origin = canvas.target.origin;
    let scale = canvas.target.scale;
    let mut scaled_font = canvas.font.snapshot(scale * zoom);
    let mut scaled = canvas.with_font(&mut scaled_font);
    scaled.target.origin.0 = (origin.0 + cx) / zoom - cx;
    scaled.target.origin.1 = (origin.1 + cy) / zoom - cy;
    scaled.target.scale = scale * zoom;
    draw(&mut scaled)
}

fn physical_bounds(rect: Rect, origin: (f64, f64), scale: f64) -> [f64; 4] {
    let left = (rect[0] + origin.0) * scale;
    let top = (rect[1] + origin.1) * scale;
    [left, top, left + rect[2] * scale, top + rect[3] * scale]
}

fn clipped_span(canvas: &Canvas<'_>, bounds: [f64; 4]) -> ([u32; 4], bool) {
    let clip = canvas.target.clip;
    let x0 = pixel_bound(bounds[0].floor()).max(clip.left);
    let x1 = pixel_bound(bounds[2].ceil())
        .min(clip.right)
        .min(canvas.target.image.width());
    let y0 = pixel_bound(bounds[1].floor()).max(clip.top);
    let y1 = pixel_bound(bounds[3].ceil())
        .min(clip.bottom)
        .min(canvas.target.image.height());
    (
        [x0, y0, x1, y1],
        x0 < x1 && y0 < y1 && canvas.target.opacity > 0.0,
    )
}

fn rounded_sdf((px, py): (f64, f64), bounds: [f64; 4], rad: f64) -> f64 {
    let dx = (bounds[0] + rad - px).max(px - bounds[2] + rad);
    let dy = (bounds[1] + rad - py).max(py - bounds[3] + rad);
    if dx > 0.0 && dy > 0.0 {
        dx.hypot(dy) - rad
    } else {
        dx.max(dy) - rad
    }
}

fn draw_curved_rim_row(
    canvas: &mut Canvas<'_>,
    row: u32,
    (bounds, [x0, x1], rad, stroke): ([f64; 4], [u32; 2], f64, f64),
    (color, alpha): (Color, f64),
) {
    let [left, top, right, bottom] = bounds;
    let py = f64::from(row) + 0.5;
    let dy = (top + rad - py).max(py - bottom + rad);
    let inset = if dy <= 0.0 {
        stroke + 0.5
    } else {
        rad.max(stroke + 0.5)
    };
    let start = pixel_bound((left + inset).ceil()).clamp(x0, x1);
    let end = pixel_bound((right - inset).floor()).clamp(start, x1);
    let span_dist = dy - rad;
    let span_outer = (0.5 - span_dist).clamp(0.0, 1.0);
    if span_outer > 0.0 {
        let span_ring = (span_outer - (0.5 - (span_dist + stroke)).clamp(0.0, 1.0)).max(0.0);
        if span_ring > 0.0 {
            canvas
                .target
                .fill_span(row, start..end, (color, span_ring * alpha));
        }
    }
    for col in (x0..start).chain(end..x1) {
        let dist = rounded_sdf((f64::from(col) + 0.5, py), bounds, rad);
        let outer = (0.5 - dist).clamp(0.0, 1.0);
        if outer > 0.0 {
            let ring = (outer - (0.5 - (dist + stroke)).clamp(0.0, 1.0)).max(0.0);
            if ring > 0.0 {
                canvas.target.blend((col, row), color, ring * alpha);
            }
        }
    }
}

pub fn draw_curved_rim(
    canvas: &mut Canvas<'_>,
    rect: Rect,
    (radius, stroke_dip): (f64, f64),
    (color, alpha): (Color, f64),
) {
    if alpha <= 0.0 || stroke_dip <= 0.0 {
        return;
    }
    let scale = canvas.target.scale;
    let bounds = physical_bounds(rect, canvas.target.origin, scale);
    let ([x0, y0, x1, y1], active) = clipped_span(canvas, bounds);
    if !active {
        return;
    }
    let rad = scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
    let stroke = stroke_dip * scale;
    for row in y0..y1 {
        draw_curved_rim_row(canvas, row, (bounds, [x0, x1], rad, stroke), (color, alpha));
    }
}

fn glass_rim_alpha(fraction: f64) -> f64 {
    let raw = if fraction < 0.35 {
        40.0 + (18.0 - 40.0) * (fraction / 0.35)
    } else if fraction < 0.70 {
        18.0 + (6.0 - 18.0) * ((fraction - 0.35) / 0.35)
    } else {
        6.0 + (2.0 - 6.0) * ((fraction - 0.70) / 0.30)
    };
    raw / 255.0
}

fn glass_surface_color(fill: Color, fraction: f64) -> Color {
    if fraction < 0.45 {
        let weight = (12.0 + (4.0 - 12.0) * (fraction / 0.45)) / 255.0;
        tint(fill, WHITE, weight)
    } else {
        let step = (fraction - 0.45) / 0.55;
        let top = tint(fill, WHITE, 4.0 / 255.0);
        let bottom = tint(fill, [0; 3], 8.0 / 255.0);
        tint(top, bottom, step)
    }
}

fn paint_glass_pill_edges(
    canvas: &mut Canvas<'_>,
    (row, py, bounds, rad): (u32, f64, [f64; 4], f64),
    [x0, start, end, x1]: [u32; 4],
    (surface, rim_alpha): (Color, f64),
) {
    let scale = canvas.target.scale;
    for col in (x0..start).chain(end..x1) {
        let dist = rounded_sdf((f64::from(col) + 0.5, py), bounds, rad);
        let outer = (0.5 - dist).clamp(0.0, 1.0);
        if outer > 0.0 {
            canvas.target.blend((col, row), surface, outer);
            let ring = (outer - (0.5 - (dist + scale)).clamp(0.0, 1.0)).max(0.0);
            if ring > 0.0 && rim_alpha > 0.0 {
                canvas.target.blend((col, row), WHITE, ring * rim_alpha);
            }
        }
    }
}

fn draw_glass_pill_row(
    canvas: &mut Canvas<'_>,
    row: u32,
    (bounds, [x0, x1], rad, span_y): ([f64; 4], [u32; 2], f64, f64),
    (fill, rim_opacity): (Color, f64),
) {
    let [left, top, right, bottom] = bounds;
    let scale = canvas.target.scale;
    let py = f64::from(row) + 0.5;
    let dy = (top + rad - py).max(py - bottom + rad);
    let fraction = ((py - top) / span_y).clamp(0.0, 1.0);
    let surface = glass_surface_color(fill, fraction);
    let rim_alpha = glass_rim_alpha(fraction) * rim_opacity;
    let inset = if dy <= 0.0 {
        scale + 0.5
    } else {
        rad.max(scale + 0.5)
    };
    let start = pixel_bound((left + inset).ceil()).clamp(x0, x1);
    let end = pixel_bound((right - inset).floor()).clamp(start, x1);
    let span_dist = dy - rad;
    let span_outer = (0.5 - span_dist).clamp(0.0, 1.0);
    if span_outer > 0.0 {
        canvas
            .target
            .fill_span(row, start..end, (surface, span_outer));
        let span_ring = (span_outer - (0.5 - (span_dist + scale)).clamp(0.0, 1.0)).max(0.0);
        if span_ring > 0.0 && rim_alpha > 0.0 {
            canvas
                .target
                .fill_span(row, start..end, (WHITE, span_ring * rim_alpha));
        }
    }
    paint_glass_pill_edges(
        canvas,
        (row, py, bounds, rad),
        [x0, start, end, x1],
        (surface, rim_alpha),
    );
}

pub fn draw_glass_pill(
    canvas: &mut Canvas<'_>,
    rect: Rect,
    radius: f64,
    (fill, rim_opacity): (Color, f64),
) {
    let scale = canvas.target.scale;
    let bounds = physical_bounds(rect, canvas.target.origin, scale);
    let ([x0, y0, x1, y1], active) = clipped_span(canvas, bounds);
    if !active {
        return;
    }
    let rad = scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
    let span_y = (bounds[3] - bounds[1]).max(1.0);
    for row in y0..y1 {
        draw_glass_pill_row(
            canvas,
            row,
            (bounds, [x0, x1], rad, span_y),
            (fill, rim_opacity),
        );
    }
}

fn segment_dist((px, py): (f64, f64), (ax, ay): (f64, f64), (bx, by): (f64, f64)) -> f64 {
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;
    let proj = if len_sq > 0.0 {
        (((px - ax) * vx + (py - ay) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - (ax + vx * proj)).hypot(py - (ay + vy * proj))
}

pub fn draw_aa_chevron(
    canvas: &mut Canvas<'_>,
    (cx, cy): (f64, f64),
    (span, stroke_dip, angle): (f64, f64, f64),
    color: Color,
) {
    let scale = canvas.target.scale;
    let pad = span * 0.6 + stroke_dip + 1.5;
    let bounds = physical_bounds(
        [cx - pad, cy - pad, pad * 2.0, pad * 2.0],
        canvas.target.origin,
        scale,
    );
    let ([x0, y0, x1, y1], active) = clipped_span(canvas, bounds);
    if !active {
        return;
    }
    let center_x = (cx + canvas.target.origin.0) * scale;
    let center_y = (cy + canvas.target.origin.1) * scale;
    let (sin_a, cos_a) = angle.sin_cos();
    let half_w = span * 0.5;
    let half_h = span * 0.28;
    let half_stroke = stroke_dip * 0.5;
    for row in y0..y1 {
        let dy = (f64::from(row) + 0.5 - center_y) / scale;
        for col in x0..x1 {
            let dx = (f64::from(col) + 0.5 - center_x) / scale;
            let local = (dx * cos_a + dy * sin_a, dy * cos_a - dx * sin_a);
            let dist = segment_dist(local, (-half_w, half_h), (0.0, -half_h)).min(segment_dist(
                local,
                (0.0, -half_h),
                (half_w, half_h),
            )) - half_stroke;
            let cov = (0.5 - dist * scale).clamp(0.0, 1.0);
            if cov > 0.0 {
                canvas.target.blend((col, row), color, cov);
            }
        }
    }
}

pub const SWITCH_BLUR: u8 = 1 << 0;
pub const SWITCH_REDUCED: u8 = 1 << 1;

pub struct StatusMenuHandoff {
    pub outgoing_snapshot: RgbaImage,
    pub forward: bool,
    pub rect: [f64; 4],
    pub velocity: [f64; 4],
    pub pose: MenuSurfaceMotionState,
}

#[derive(Clone, Copy, Debug)]
pub struct SwitchContext {
    pub target: [f64; 4],
    pub scale: f64,
    pub now_ms: f64,
    pub flags: u8,
}

fn resting_surface() -> MenuSurfaceMotionState {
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

fn reuse_image(slot: &mut Option<RgbaImage>, (w, h): (u32, u32), fill: [u8; 4]) -> &mut RgbaImage {
    let (w, h) = (w.max(1), h.max(1));
    let same_dims = slot.as_ref().is_some_and(|img| img.dimensions() == (w, h));
    if !same_dims {
        let mut raw = slot.take().map_or_else(Vec::new, RgbaImage::into_raw);
        raw.clear();
        raw.resize(w as usize * h as usize * 4, 0);
        *slot = RgbaImage::from_raw(w, h, raw);
    }
    let img = slot.get_or_insert_with(|| RgbaImage::new(w, h));
    for px in img.as_mut().as_chunks_mut::<4>().0 {
        *px = fill;
    }
    img
}

fn crop_status_content_into<'a>(
    image: &RgbaImage,
    (width, height): (f64, f64),
    scale: f64,
    slot: &'a mut Option<RgbaImage>,
) -> &'a mut RgbaImage {
    let content_w = pixel_bound((width * scale).round()).max(1);
    let content_h = pixel_bound((height * scale).round()).max(1);
    let origin_x = pixel_bound((LEFT * scale).round());
    let origin_y = pixel_bound((TOP * scale).round());
    let out = reuse_image(slot, (content_w, content_h), [0, 0, 0, 255]);
    let copy_w = content_w.min(image.width().saturating_sub(origin_x));
    let copy_h = content_h.min(image.height().saturating_sub(origin_y));
    let img_w = image.width() as usize;
    for row in 0..copy_h {
        let src_start = ((origin_y + row) as usize * img_w + origin_x as usize) * 4;
        let dst_start = (row as usize * content_w as usize) * 4;
        let bytes = copy_w as usize * 4;
        out.as_mut()[dst_start..dst_start + bytes]
            .copy_from_slice(&image.as_raw()[src_start..src_start + bytes]);
    }
    out
}

pub fn crop_status_content(
    image: &RgbaImage,
    (width, height): (f64, f64),
    scale: f64,
) -> RgbaImage {
    let mut slot = None;
    let _ = crop_status_content_into(image, (width, height), scale, &mut slot);
    slot.unwrap_or_else(|| RgbaImage::new(1, 1))
}

fn pad_content_into<'a>(
    source: &RgbaImage,
    (width, height): (u32, u32),
    slot: &'a mut Option<RgbaImage>,
) -> &'a mut RgbaImage {
    let out = reuse_image(slot, (width.max(1), height.max(1)), [0, 0, 0, 255]);
    let copy_w = width.min(source.width());
    let copy_h = height.min(source.height());
    let out_w = out.width() as usize;
    for row in 0..copy_h {
        let src_start = row as usize * source.width() as usize * 4;
        let dst_start = row as usize * out_w * 4;
        let bytes = copy_w as usize * 4;
        out.as_mut()[dst_start..dst_start + bytes]
            .copy_from_slice(&source.as_raw()[src_start..src_start + bytes]);
    }
    out
}

fn pad_content(source: &RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    let mut slot = None;
    let _ = pad_content_into(source, (width, height), &mut slot);
    slot.unwrap_or_else(|| RgbaImage::new(1, 1))
}

fn blit_rounded_row(
    dst_row: &mut [[u8; 4]],
    src_row: &[[u8; 4]],
    (row, ox, x0, x1): (u32, u32, u32, u32),
    (inner, rad): ([f64; 4], f64),
) {
    let py = f64::from(row) + 0.5;
    let dy = (inner[1] + rad - py).max(py - inner[3] + rad);
    if dy - rad > -0.5 {
        return;
    }
    let inset = if dy <= 0.0 { 0.5 } else { rad.max(0.5) };
    let start = pixel_bound((inner[0] + inset).ceil()).clamp(x0, x1);
    let end = pixel_bound((inner[2] - inset).floor()).clamp(start, x1);
    if start < end {
        let len = (end - start) as usize;
        let s0 = (start - ox) as usize;
        dst_row[start as usize..end as usize].copy_from_slice(&src_row[s0..s0 + len]);
    }
    for col in (x0..start).chain(end..x1) {
        if rounded_sdf((f64::from(col) + 0.5, py), inner, rad) <= -0.5 {
            dst_row[col as usize] = src_row[(col - ox) as usize];
        }
    }
}

fn blit_rounded_content(
    dst: &mut RgbaImage,
    content: &RgbaImage,
    (width, height): (f64, f64),
    scale: f64,
) {
    let inner = [
        (LEFT + 1.0) * scale,
        (TOP + 1.0) * scale,
        (LEFT + width - 1.0) * scale,
        (TOP + height - 1.0) * scale,
    ];
    let rad = (11.0 * scale)
        .min((inner[2] - inner[0]) * 0.5)
        .min((inner[3] - inner[1]) * 0.5);
    let (ox, oy) = (
        pixel_bound((LEFT * scale).round()),
        pixel_bound((TOP * scale).round()),
    );
    let x0 = pixel_bound(inner[0].floor()).max(ox);
    let x1 = pixel_bound(inner[2].ceil())
        .min(dst.width())
        .min(ox.saturating_add(content.width()));
    let y0 = pixel_bound(inner[1].floor()).max(oy);
    let y1 = pixel_bound(inner[3].ceil())
        .min(dst.height())
        .min(oy.saturating_add(content.height()));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (dst_stride, src_stride) = (dst.width() as usize, content.width() as usize);
    let (dst_px, _) = dst.as_mut().as_chunks_mut::<4>();
    let (src_px, _) = content.as_raw().as_chunks::<4>();
    for row in y0..y1 {
        let dst_row = &mut dst_px[row as usize * dst_stride..][..dst_stride];
        let src_row = &src_px[(row - oy) as usize * src_stride..][..src_stride];
        blit_rounded_row(dst_row, src_row, (row, ox, x0, x1), (inner, rad));
    }
}

pub struct StatusMenuMorph {
    pos: MenuSurfaceMotionState,
    size: MenuSurfaceMotionState,
    target_size: (f64, f64),
    wave: Wave,
    wave_dims: (u32, u32),
    presented: Option<RgbaImage>,
    scratch_crop: Option<RgbaImage>,
    scratch_wipe: Option<RgbaImage>,
    active: bool,
}

impl Default for StatusMenuMorph {
    fn default() -> Self {
        Self {
            pos: resting_surface(),
            size: resting_surface(),
            target_size: (0.0, 0.0),
            wave: Wave::default(),
            wave_dims: (0, 0),
            presented: None,
            scratch_crop: None,
            scratch_wipe: None,
            active: false,
        }
    }
}

impl StatusMenuMorph {
    fn start_wave(&mut self, outgoing: &RgbaImage, forward: bool, ctx: SwitchContext) {
        let target_w = pixel_bound((ctx.target[2] * ctx.scale).round()).max(1);
        let target_h = pixel_bound((ctx.target[3] * ctx.scale).round()).max(1);
        self.wave_dims = (
            outgoing.width().max(target_w),
            outgoing.height().max(target_h),
        );
        let padded = pad_content(outgoing, self.wave_dims);
        let animate = ctx.flags & SWITCH_BLUR != 0;
        let now = Duration::from_secs_f64((ctx.now_ms / 1000.0).max(0.0));
        self.wave.begin(
            (&padded, ctx.scale),
            (Axis::Vertical, forward),
            (now, animate),
        );
    }

    fn clear_buffers(&mut self) {
        self.presented = None;
        self.scratch_crop = None;
        self.scratch_wipe = None;
    }

    pub fn start(&mut self, handoff: &StatusMenuHandoff, ctx: SwitchContext) {
        self.pos = resting_surface();
        self.size = resting_surface();
        self.target_size = (ctx.target[2], ctx.target[3]);
        self.wave = Wave::default();
        self.clear_buffers();
        if ctx.flags & SWITCH_REDUCED != 0 {
            self.active = false;
            return;
        }
        self.pos.x = handoff.rect[0] - ctx.target[0] - handoff.pose.x;
        self.pos.y = handoff.rect[1] - ctx.target[1] - handoff.pose.y;
        self.pos.x_velocity = handoff.velocity[0];
        self.pos.y_velocity = handoff.velocity[1];
        self.size.x = handoff.rect[2] - ctx.target[2];
        self.size.y = handoff.rect[3] - ctx.target[3];
        self.size.x_velocity = handoff.velocity[2];
        self.size.y_velocity = handoff.velocity[3];
        self.start_wave(&handoff.outgoing_snapshot, handoff.forward, ctx);
        self.active = true;
    }

    pub fn retarget_size(&mut self, target: (f64, f64)) {
        if !self.active {
            return;
        }
        let dw = self.target_size.0 - target.0;
        let dh = self.target_size.1 - target.1;
        if dw.abs() <= 1e-6 && dh.abs() <= 1e-6 {
            return;
        }
        self.size.x += dw;
        self.size.y += dh;
        self.target_size = target;
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) -> bool {
        if !self.active {
            return true;
        }
        if reduced {
            self.pos = resting_surface();
            self.size = resting_surface();
            self.wave.stop();
            self.clear_buffers();
            self.active = false;
            return true;
        }
        let morph_dt = seconds.max(0.0) / 1.75;
        let pos_done = step_menu_surface(&mut self.pos, morph_dt, false);
        let size_done = step_menu_surface(&mut self.size, morph_dt, false);
        self.wave.advance(seconds);
        if pos_done && size_done && !self.wave.active() {
            self.clear_buffers();
            self.active = false;
        }
        !self.active
    }

    pub fn moving(&self) -> bool {
        self.active
    }

    pub fn offset(&self) -> (f64, f64) {
        if self.active {
            (self.pos.x, self.pos.y)
        } else {
            (0.0, 0.0)
        }
    }

    pub fn velocity(&self) -> [f64; 4] {
        if self.active {
            [
                self.pos.x_velocity,
                self.pos.y_velocity,
                self.size.x_velocity,
                self.size.y_velocity,
            ]
        } else {
            [0.0; 4]
        }
    }

    pub fn current_size(&self, target: (f64, f64)) -> (f64, f64) {
        if self.active {
            (
                (target.0 + self.size.x).max(24.0),
                (target.1 + self.size.y).max(24.0),
            )
        } else {
            target
        }
    }

    // A second switch or dismissal must continue from the partially revealed frame.
    pub fn presented<'a>(&'a self, source: &'a RgbaImage) -> &'a RgbaImage {
        self.presented.as_ref().unwrap_or(source)
    }

    pub fn compose(
        &mut self,
        source: &RgbaImage,
        target: (f64, f64),
        scale: f64,
    ) -> Option<&RgbaImage> {
        if !self.active {
            return None;
        }
        self.retarget_size(target);
        let (cur_w, cur_h) = self.current_size(target);
        let _ = crop_status_content_into(source, target, scale, &mut self.scratch_crop);
        let use_wipe = if self.wave.active()
            && let Some(crop) = &self.scratch_crop
        {
            if crop.width() > self.wave_dims.0 || crop.height() > self.wave_dims.1 {
                self.wave.stop();
                false
            } else {
                let wipe = pad_content_into(crop, self.wave_dims, &mut self.scratch_wipe);
                self.wave.paint(wipe);
                true
            }
        } else {
            false
        };
        let content = if use_wipe {
            self.scratch_wipe.as_ref()
        } else {
            self.scratch_crop.as_ref()
        }?;
        let out_w = pixel_bound(((cur_w + 2.0 * LEFT) * scale).round()).max(1);
        let out_h = pixel_bound(((cur_h.ceil() + TOP + 24.0) * scale).round()).max(1);
        let out = reuse_image(&mut self.presented, (out_w, out_h), [0; 4]);
        shell(out, cur_w, cur_h, scale);
        blit_rounded_content(out, content, (cur_w, cur_h), scale);
        self.presented.as_ref()
    }
}

pub fn stable_key(salt: u8, text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64 ^ u64::from(salt);
    for &byte in text.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[derive(Default)]
pub struct CheckedFades {
    items: Vec<(u64, Tween)>,
    seen: TypedArena<u64>,
    initialized: bool,
}

impl CheckedFades {
    pub fn sync(&mut self, rows: impl Iterator<Item = (u64, bool)>, duration: f64) {
        self.sync_inner(rows, duration, false);
    }

    pub fn sync_keep_new(&mut self, rows: impl Iterator<Item = (u64, bool)>, duration: f64) {
        self.sync_inner(rows, duration, true);
    }

    fn sync_inner(
        &mut self,
        rows: impl Iterator<Item = (u64, bool)>,
        duration: f64,
        snap_new: bool,
    ) {
        self.seen.reset();
        for (key, checked) in rows {
            let _ = self.seen.push(key);
            self.sync_row((key, f64::from(checked)), (duration, snap_new));
        }
        self.prune_unseen();
        self.initialized = true;
    }

    fn sync_row(&mut self, (key, target): (u64, f64), (duration, snap_new): (f64, bool)) {
        if let Some((_, tween)) = self.items.iter_mut().find(|(k, _)| *k == key) {
            if self.initialized {
                tween.set(target, duration);
            } else {
                tween.snap(target);
            }
            return;
        }
        let start = if !self.initialized || snap_new {
            target
        } else {
            0.0
        };
        let mut tween = Tween::new(start);
        if self.initialized && !snap_new {
            tween.set(target, duration);
        }
        self.items.push((key, tween));
    }

    fn prune_unseen(&mut self) {
        let seen = self.seen.as_slice();
        let mut index = 0;
        while index < self.items.len() {
            if seen.contains(&self.items[index].0) {
                index += 1;
            } else {
                let _ = self.items.swap_remove(index);
            }
        }
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        for (_, tween) in &mut self.items {
            if reduced {
                tween.snap(tween.target());
            } else {
                tween.advance(seconds);
            }
        }
    }

    pub fn advance_opacity(&mut self, seconds: f64, reduced: bool) {
        for (_, tween) in &mut self.items {
            tween.advance_opacity(seconds, reduced);
        }
    }

    pub fn moving(&self) -> bool {
        self.items.iter().any(|(_, tween)| tween.moving())
    }

    pub fn value(&self, key: u64, fallback: bool) -> f64 {
        self.items
            .iter()
            .find(|(k, _)| *k == key)
            .map_or_else(|| f64::from(fallback), |(_, tween)| tween.value())
    }
}

pub const SCROLL: f64 = 16.8;

#[derive(Debug, PartialEq)]
pub enum ScrollPress {
    Move(f64),
    Grip(f64),
}

#[derive(Clone, Copy)]
pub struct Scrollbar {
    x: f64,
    top: f64,
    view: f64,
    thumb_y: f64,
    thumb_height: f64,
    units_per_dip: f64,
}

impl Scrollbar {
    pub fn new((x, top): (f64, f64), (view, extent): (f64, f64), offset: f64) -> Option<Self> {
        let range = extent - view;
        let track = view - 2.0 * SCROLL;
        if range <= 0.0 || track <= 8.0 {
            return None;
        }
        let thumb_height = (track * view / extent).max(8.0);
        let travel = track - thumb_height;
        Some(Self {
            x,
            top,
            view,
            thumb_y: top + SCROLL + travel * offset.clamp(0.0, range) / range,
            thumb_height,
            units_per_dip: range / travel,
        })
    }

    pub fn in_viewport(&self, y: f64) -> bool {
        (self.top..self.top + self.view).contains(&y)
    }

    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        (self.x + LEFT..self.x + LEFT + SCROLL).contains(&x) && self.in_viewport(y)
    }

    pub fn press(&self, y: f64) -> ScrollPress {
        if y < self.top + SCROLL {
            ScrollPress::Move(-16.0)
        } else if y >= self.top + self.view - SCROLL {
            ScrollPress::Move(16.0)
        } else if y < self.thumb_y {
            ScrollPress::Move(-self.view)
        } else if y >= self.thumb_y + self.thumb_height {
            ScrollPress::Move(self.view)
        } else {
            ScrollPress::Grip(y - self.thumb_y)
        }
    }

    pub fn drag(&self, grip: f64, y: f64) -> f64 {
        (y - grip - self.top - SCROLL) * self.units_per_dip
    }

    pub fn draw(&self, canvas: &mut Canvas<'_>) {
        let (x, top, view) = (self.x, self.top, self.view);
        let (y, thumb) = (self.thumb_y, self.thumb_height);
        let scale = canvas.target.scale;
        let snap = |v: f64| (v * scale).round() / scale;
        let left = snap(x + LEFT) - LEFT;
        let width = snap(x + LEFT + SCROLL) - LEFT - left;
        canvas.fill(
            [left, snap(top), width, snap(top + view) - snap(top)],
            0.0,
            [240; 3],
        );
        canvas.fill(
            [left, snap(y), width, snap(y + thumb) - snap(y)],
            0.0,
            [204; 3],
        );
        for (center, angle) in [
            (top + SCROLL / 2.0, 0.0),
            (top + view - SCROLL / 2.0, std::f64::consts::PI),
        ] {
            draw_aa_chevron(canvas, (x + 8.5, center), (6.5, 1.3, angle), [156; 3]);
        }
    }
}

pub fn smooth_wheel_step(current: f64, target: f64, seconds: f64, reduced: bool) -> (f64, bool) {
    let diff = target - current;
    if reduced || diff.abs() <= 0.25 {
        return (target, true);
    }
    let alpha = 1.0 - (-seconds.max(0.0) / 0.065).exp();
    let next = current + diff * alpha;
    if (target - next).abs() <= 0.25 {
        (target, true)
    } else {
        (next, false)
    }
}
