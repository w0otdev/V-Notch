use super::Result;
use super::canvas::{Canvas, Color, Rect, Target, WHITE, layout_count, pixel_bound, tint};
use super::motion::{Frame, progress};
use super::render::byte;
use super::settings_editor::SWATCHES;
use super::text::{Font, Weight};
use super::tray::{
    CardAnimPose, CardPose, CardViewport, CategoryInteractionPose, CategoryPillPose,
    CategorySlotGeom, ChromePose, ClosingMenu, CopiedPose, Hit, LockPose, MenuRow, MenuSurfacePose,
    ModalPose, Overlay, TextField, Tray,
};
use super::tray_store::Approval;
use image::{GrayImage, RgbaImage};
use std::collections::HashMap;
use vnotch_core::clipboard::model::SizeUnit;
use vnotch_core::clipboard::tray_ui::{
    EntrySourceLabel, match_tray_icon_extension, resolve_entry_source_icon,
    resolve_entry_source_label, tray_icon_for_clipboard_kind,
};
use vnotch_core::clipboard::{ClipboardEntry, ClipboardKind, ClipboardSearchCard, EntryId};
use vnotch_core::glass::gaussian_box_radii;
use vnotch_core::imaging::blur::{box_blur_horizontal, box_blur_vertical};
use zeroize::Zeroize;

const ACCENT: Color = [215, 217, 222];
pub(crate) const GLASS_READING_SHADE: f64 = 0.67;
pub(crate) const SURFACE: Color = [32, 32, 40];
const APPROVAL_LINE: f64 = 16.11;
const APPROVAL_BUTTON: f64 = 26.32;
pub(crate) const DELETE: Color = [255, 69, 58];
type Labels = HashMap<String, String>;

pub(crate) fn resolve_accent(accent: &str) -> (Color, Color) {
    let key = accent.trim();
    if key.is_empty() || key.eq_ignore_ascii_case("default") || key.eq_ignore_ascii_case("slate") {
        return (ACCENT, [228, 230, 235]);
    }
    if key.eq_ignore_ascii_case("graphite") {
        return ([158, 162, 170], [186, 190, 198]);
    }
    if let Some(&(_, base, strong)) = SWATCHES.iter().find(|s| s.0.eq_ignore_ascii_case(key)) {
        return (base, strong);
    }
    if let Some(hex) = key.strip_prefix('#')
        && hex.len() == 6
        && let Ok(val) = u32::from_str_radix(hex, 16)
    {
        let [_, red, green, blue] = val.to_be_bytes();
        let base = [red, green, blue];
        return (base, tint(base, WHITE, 0.25));
    }
    (ACCENT, [228, 230, 235])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layout;
    use crate::motion::MainView;
    use crate::render::Renderer;
    use vnotch_core::platform::NotchView;

    #[test]
    fn tray_header_delays_and_reduced_fades_match_clipboard_layers() {
        let mut tray = Tray::default();
        tray.prepare_open(Some(0.0));
        let mut frame = Frame {
            now: 10.0,
            ..Frame::default()
        };
        let layers = TrayLayers::sample(&tray, &frame);
        assert!(layers.search.0 > 0.0 && layers.search.1 < 6.0);
        assert_eq!(layers.toolbar, (0.0, 6.0));
        assert_eq!(layers.categories, (0.0, 8.0));
        assert_eq!(layers.cards, (1.0, 0.0));
        tray.set_motion_mode(true);
        frame.now = 40.0;
        let reduced = TrayLayers::sample(&tray, &frame);
        assert_eq!(reduced.search, (0.875, 0.0));
        assert_eq!(reduced.cards, reduced.search);
        tray.prepare_open(None);
        assert_eq!(TrayLayers::sample(&tray, &frame).toolbar, (1.0, 0.0));
    }

    #[test]
    fn dust_follows_the_text_bounds_on_reveal_then_recovers_the_masked_size() -> Result<()> {
        use crate::tray_store::{Command, Feedback, Reply};
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        let mut card = ClipboardSearchCard::default();
        card.entry.is_sensitive = true;
        card.entry.byte_size = 30;
        let id = card.entry.id;
        view.tray.data.page.cards.push(card);
        view.tray.sync_masks(2000.0, false)?;
        let mut ui = Renderer::new(96, false)?;
        let frame = view.frame(2000.0);
        ui.draw(&frame, &Default::default(), &view)?;
        assert_eq!(ui.tray.as_ref().unwrap().dust_pixels.len(), 182 * 42);
        let version = view.tray.request(Command::Reveal(id)).version;
        view.tray.receive(
            Reply {
                version,
                data: None,
                feedback: Feedback::Reveal(
                    id,
                    zeroize::Zeroizing::new("test card: 4111 1111 1111 1111".into()),
                ),
            },
            2001.0,
        );
        ui.draw(&frame, &Default::default(), &view)?;
        let revealed_len = ui.tray.as_ref().unwrap().dust_pixels.len();
        assert!(revealed_len > 0 && revealed_len < 182 * 42);
        view.tray.masks.get_mut(&id).unwrap().hide();
        view.tray.sync_masks(2111.0, false)?;
        ui.draw(&frame, &Default::default(), &view)?;
        assert_eq!(ui.tray.as_ref().unwrap().dust_pixels.len(), 182 * 42);
        Ok(())
    }

    #[test]
    fn masked_hit_never_copies_and_all_menu_actions_fit_the_viewport() -> Result<()> {
        use vnotch_core::clipboard::ClipboardLabel;
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        let mut card = ClipboardSearchCard::default();
        card.entry.is_sensitive = true;
        card.entry.byte_size = 16;
        let id = card.entry.id;
        view.tray.data.page.cards.push(card);
        for i in 0..4 {
            view.tray.data.labels.push(ClipboardLabel {
                id: format!("label:{i:032x}"),
                name: format!("Category {i}"),
            });
        }
        view.tray.sync_masks(1900.0, false)?;
        let mut ui = Renderer::new(120, false)?;
        let frame = view.frame(1900.0);
        ui.draw(&frame, &Default::default(), &view)?;
        let panel = ui.tray.as_ref().unwrap();
        let hit = panel.hit((48.0, 114.0));
        assert_eq!(hit, Hit::Reveal(id));
        assert_eq!(panel.hit((48.0, 150.0)), Hit::Card(id));
        assert!(view.tray.open_menu(&hit, (910.0, 250.0)));
        ui.draw(&frame, &Default::default(), &view)?;
        let menu = &ui.tray.as_ref().unwrap().hits;
        assert_eq!(menu.len(), 9);
        assert!(menu.iter().any(|(_, action)| *action == hit));
        assert!(
            menu.iter()
                .all(|([_, y, _, h], _)| *y >= 0.0 && y + h <= 268.0)
        );
        Ok(())
    }

    #[test]
    fn card_sizes_use_the_metadata_unit_and_the_selected_decimal_separator() {
        assert_eq!(format_size(7, SizeUnit::Bytes, "{0} bytes", "."), "7 bytes");
        assert_eq!(format_size(1024, SizeUnit::Kb, "", ","), "1 KB");
        assert_eq!(format_size(25452, SizeUnit::Kb, "", ","), "24,9 KB");
        assert_eq!(format_size(1_234_567, SizeUnit::Mb, "", "."), "1.2 MB");
        assert_eq!(format_size(1280, SizeUnit::Kb, "", "."), "1.3 KB");
        assert_eq!(format_size(0, SizeUnit::Bytes, "{0} bytes", "."), "");
    }

    #[test]
    fn approval_sizes_names_and_buttons_follow_locale_and_viewport() -> Result<()> {
        use vnotch_core::clipboard::ClipboardCapture;
        let item = Approval::new(
            Box::new(ClipboardCapture {
                file_paths: ["a.txt", "b.pdf", "c.dat", "d.mp4"]
                    .into_iter()
                    .map(|name| format!(r"C:\Temp\{name}"))
                    .collect(),
                ..Default::default()
            }),
            53 * 1024 * 1024 + 512 * 1024,
        );
        let mut item = item;
        let format = NumberFormat::new("vi-VN")?;
        let text = approval_message("{1} {0:N1}", &item, &format);
        assert_eq!(text, "a.txt, b.pdf +2 53,5");
        item.file_bytes = 1234 * 1_048_576 + 524_288;
        assert_eq!(approval_message("{0:N1}", &item, &format), "1.234,5");
        assert_eq!(NumberFormat::new("hi-IN")?.grouped(1_234_567), "12,34,567");
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.overlay = Overlay::Approve(item);
        for dpi in [96, 120, 144, 192] {
            let mut renderer = Renderer::new(dpi, false)?;
            for width in [420.0, 920.0] {
                view.tray.width = width;
                let frame = view.frame(1800.0);
                renderer.draw(&frame, &Default::default(), &view)?;
                let panel = renderer.tray.as_ref().unwrap();
                assert_eq!(panel.hits.len(), 2);
                for (([x, y, w, h], hit), target) in
                    panel.hits.iter().zip([Hit::Accept, Hit::Cancel])
                {
                    assert!(*x >= 8.0 && *y >= 76.0 && x + w <= width - 8.0 && y + h <= 260.0);
                    assert_eq!(hit, &target);
                    assert_eq!(panel.hit((x + w / 2.0, y + h / 2.0)), target);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn tray_hit_regions_stay_in_bounds_when_scrolled_and_resized() -> Result<()> {
        for dpi in [96, 120, 144, 192] {
            let mut view = MainView::new(Layout {
                island: false,
                widget: true,
            })?;
            let mut renderer = Renderer::new(dpi, false)?;
            view.toggle(0.0);
            view.navigate(NotchView::Secondary, 1000.0);
            view.tray.data = crate::compare::sample_cards();
            let id = view.tray.data.page.cards[0].entry.id;
            view.tray.selection.ids_mut().insert(id);
            for width in [420.0, 560.0, 920.0, 624.0] {
                view.tray.width = width;
                view.tray.strip.scroll.offset = 40.0;
                view.tray.cards.offset = 35.0;
                let frame = view.frame(1800.0);
                assert_eq!(frame.width, width);
                renderer.draw(&frame, &Default::default(), &view)?;
                let panel = renderer.tray.as_ref().unwrap();
                assert_eq!(panel.hit((16.0, 135.0)), Hit::Card(id));
                assert_eq!(panel.hit((13.0, 135.0)), Hit::Background);
                assert_eq!(panel.hit((19.0, 54.0)), Hit::Background);
                assert_eq!(panel.hit((width - 74.0, 14.0)), Hit::Delete);
                assert_eq!(panel.hit((width - 106.0, 14.0)), Hit::SelectAll);
                assert_eq!(panel.hit((width - 138.0, 14.0)), Hit::Add);
                for ([x, y, w, h], hit) in &panel.hits {
                    assert!(*x >= 0.0 && *y >= 0.0 && x + w <= width && y + h <= 268.0);
                    assert_eq!(&panel.hit((x + w / 2.0, y + h / 2.0)), hit);
                }
            }
            view.tray.selection.ids_mut().clear();
            renderer.draw(&view.frame(1800.0), &Default::default(), &view)?;
            assert_eq!(
                renderer.tray.as_ref().unwrap().hit((624.0 - 74.0, 14.0)),
                Hit::Empty
            );
        }
        Ok(())
    }

    fn assert_corners_clean(image: &RgbaImage, rect: Rect, radius: f64) {
        let [left, top, width, height] = rect;
        let rx = radius.min(width * 0.5).min(height * 0.5);
        let right = left + width;
        let bottom = top + height;
        let x0 = pixel_bound(left.floor());
        let x1 = pixel_bound(right.ceil()).min(image.width());
        let y0 = pixel_bound(top.floor());
        let y1 = pixel_bound(bottom.ceil()).min(image.height());
        for row in y0..y1 {
            let py = f64::from(row) + 0.5;
            let dy = (top + rx - py).max(py - bottom + rx);
            for col in x0..x1 {
                let px = f64::from(col) + 0.5;
                let dx = (left + rx - px).max(px - right + rx);
                if dx > 0.0 && dy > 0.0 && dx.hypot(dy) > rx + 0.7 {
                    assert_eq!(&image.get_pixel(col, row).0[..3], &[0, 0, 0], "{col}/{row}");
                }
            }
        }
    }

    #[test]
    fn drop_border_analytic_sdf_has_no_corner_double_blend_or_seam() {
        for (width, scale) in [(420.0, 1.0), (920.0, 1.0), (920.0, 1.5)] {
            let shape = RoundedDash::new(width);
            let start = dash_signed_distance(0.0, shape.perimeter);
            let wrap = dash_signed_distance(shape.perimeter - 1e-6, shape.perimeter);
            assert!((start - wrap).abs() < 1e-4, "{width}: {start} vs {wrap}");
            let w = pixel_bound((width * scale).ceil());
            let h = pixel_bound((268.0 * scale).ceil());
            let mut image = RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]));
            let mut target = Target {
                clip: super::super::clock::Clip {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                image: &mut image,
                origin: (0.0, 0.0),
                scale,
                opacity: 0.5,
            };
            paint_drop_border(&mut target, width);
            let peak = image.pixels().map(|pixel| pixel[0]).max().unwrap_or(0);
            assert!((57..=59).contains(&peak), "{width}@{scale}: peak {peak}");
        }
    }

    #[test]
    fn tray_pills_buttons_cards_and_menu_never_bleed_outside_rounded_corners() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let mut image = RgbaImage::from_pixel(460, 240, image::Rgba([0, 0, 0, 255]));
        let mut canvas = Canvas {
            target: Target {
                clip: super::super::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 460,
                    bottom: 240,
                },
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };
        let (pill, button, actions) = (
            [20.0, 20.0, 120.0, 28.0],
            [160.0, 20.0, 28.0, 28.0],
            [200.0, 20.0, 68.0, 24.0],
        );
        let (card, menu) = ([20.0, 70.0, 210.0, 158.0], [250.0, 70.0, 200.0, 122.0]);
        paint_glass_pill(&mut canvas, pill, 14.0, [54, 62, 74]);
        paint_glass_pill(&mut canvas, button, 14.0, [36; 3]);
        paint_glass_pill(&mut canvas, actions, 7.0, [24; 3]);
        paint_menu_shell_anchored(&mut canvas, menu, (1.0, 1.0), (0.5, 0.5));
        let style = CardStyle {
            highlight: 12.0,
            rim_boost: 44.0 / 255.0,
            scale: 1.0,
        };
        paint_media(
            &mut canvas.target,
            (card[0], card[1]),
            &CardFill {
                photo: None,
                solid: None,
                direct: false,
                photo_alpha: 1.0,
            },
            style,
        );
        for (rect, radius) in [
            (pill, 14.0),
            (button, 14.0),
            (actions, 7.0),
            (card, 12.0),
            (menu, 12.0),
        ] {
            assert_corners_clean(&image, rect, radius);
        }
        Ok(())
    }

    fn region_edge_contrast(image: &RgbaImage, [x0, y0, x1, y1]: [u32; 4]) -> u8 {
        let mut peak = 0u8;
        for y in y0..y1 {
            for x in x0..x1 {
                let c = image.get_pixel(x, y)[0];
                peak = peak
                    .max(c.abs_diff(image.get_pixel(x + 1, y)[0]))
                    .max(c.abs_diff(image.get_pixel(x, y + 1)[0]));
            }
        }
        peak
    }

    #[test]
    fn modal_overlay_blurs_cards_only_when_blur_effects_enabled() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.width = 920.0;
        view.tray.data = crate::compare::sample_cards();
        let id = view.tray.data.page.cards[0].entry.id;
        let frame = view.frame(1800.0);
        let mut ui = Renderer::new(96, false)?;
        let card_box = [56, 95, 250, 235];
        for overlay in [
            Overlay::Confirm(vec![id], false),
            Overlay::Label("Work".into()),
        ] {
            view.tray.overlay = overlay;
            view.settings.enable_blur_effects = true;
            ui.draw(&frame, &Default::default(), &view)?;
            let blurred = ui.surface.clone();
            view.settings.enable_blur_effects = false;
            ui.draw(&frame, &Default::default(), &view)?;
            assert!(blurred != ui.surface);
            assert!(
                region_edge_contrast(&blurred, card_box)
                    < region_edge_contrast(&ui.surface, card_box)
            );
        }
        Ok(())
    }

    #[test]
    fn drop_feedback_and_category_reorder_are_inactive_at_rest_and_paint_when_active() -> Result<()>
    {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        let frame = view.frame(1800.0);
        let mut ui = Renderer::new(96, false)?;
        ui.draw(&frame, &Default::default(), &view)?;
        let baseline = ui.surface.clone();
        assert!(!ui.tray.as_ref().unwrap().category_slots.is_empty());
        view.tray.play_drop_feedback(1800.0);
        ui.draw(&frame, &Default::default(), &view)?;
        assert!(ui.surface != baseline);
        view.tray.reset_drop_feedback();
        ui.draw(&frame, &Default::default(), &view)?;
        assert_eq!(ui.surface, baseline);
        Ok(())
    }

    fn badge_pixels(surface: &RgbaImage, left: u32) -> Vec<[u8; 4]> {
        let mut out = Vec::with_capacity(400);
        for row in 216..236 {
            for col in left..left + 20 {
                out.push(surface.get_pixel(col, row).0);
            }
        }
        out
    }

    #[test]
    fn tray_view_renders_hydrated_windows_badge_while_empty_source_keeps_notes() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data = crate::compare::sample_cards();
        let frame = view.frame(1800.0);
        let mut ui = Renderer::new(96, false)?;
        ui.draw(&frame, &Default::default(), &view)?;
        let notes_card0 = badge_pixels(&ui.surface, 67);
        let notes_card1 = badge_pixels(&ui.surface, 289);
        let icon = crate::shell_icon_cache::extract_app_icon_rgba(r"C:\Windows\explorer.exe", true)
            .unwrap();
        let custom_exe = r"C:\Apps\custom.exe";
        view.tray.data.page.cards[0].entry.source_app = "CustomApp".into();
        view.tray.data.page.cards[0].entry.source_executable = custom_exe.into();
        view.tray
            .icons
            .set_source_icon(custom_exe, std::sync::Arc::new(icon));
        ui.draw(&frame, &Default::default(), &view)?;
        let hydrated_card0 = badge_pixels(&ui.surface, 67);
        let kept_card1 = badge_pixels(&ui.surface, 289);
        assert_ne!(hydrated_card0, notes_card0);
        assert!(hydrated_card0.iter().any(|p| p[0] != p[1] || p[1] != p[2]));
        assert_eq!(kept_card1, notes_card1);
        Ok(())
    }

    #[test]
    fn cached_card_preserves_coverage_over_glass() {
        let _overlay = crate::canvas::GlassOverlay::begin();
        let mut image = RgbaImage::new(3, 1);
        let mut target = dash_target(&mut image, (0., 0.), 1.);
        target.opacity = 1.;
        let mut card = RgbaImage::new(1, 1);
        card.as_mut().copy_from_slice(&[240, 180, 120, 255]);
        blit_card_surface(&mut target, &card, (0, 0));
        blit_card_surface_alpha(&mut target, &card, (1, 0), 0.5);
        card.as_mut().copy_from_slice(&[120, 90, 60, 128]);
        blit_card_surface(&mut target, &card, (2, 0));
        assert_eq!(image.get_pixel(0, 0).0, [240, 180, 120, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [120, 90, 60, 128]);
        let mut scaled = [[0; 4]];
        blend_scaled_row(
            (&[[120, 90, 60, 128]], &mut scaled),
            (1, 0, 0),
            (0, 255),
            (0.5, 1., 0..1),
        );
        assert_eq!(scaled[0], [120, 90, 60, 128]);
        assert_eq!(image.get_pixel(2, 0).0, scaled[0]);
    }

    fn dash_target(image: &mut RgbaImage, origin: (f64, f64), scale: f64) -> Target<'_> {
        let (width, height) = image.dimensions();
        let clip = super::super::clock::Clip {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        Target {
            clip,
            image,
            origin,
            scale,
            opacity: 0.75,
        }
    }

    #[test]
    fn glass_dialog_buttons_distinguish_cancel_primary_and_delete() -> Result<()> {
        let mut image = RgbaImage::new(180, 120);
        let mut font = Font::display(96, Weight::Bold)?;
        let mut canvas = Canvas {
            target: dash_target(&mut image, (0., 0.), 1.),
            font: &mut font,
        };
        let pose = crate::tray::ControlPose {
            transform: Default::default(),
            hover: 0.,
            press: 0.,
        };
        for (y, action) in [(0., None), (40., Some(ACCENT)), (80., Some(DELETE))] {
            paint_dialog_button(&mut canvas, [0., y, 162., 32.], ("OK", action, true), pose)?;
            assert_eq!(canvas.target.opacity, 0.75);
        }
        let cancel = image.get_pixel(24, 16);
        let primary = image.get_pixel(24, 56);
        let delete = image.get_pixel(24, 96);
        assert!(cancel[3] > 0 && cancel[3] < primary[3]);
        assert!(delete[0] > delete[1]);
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        Ok(())
    }

    #[test]
    fn drop_border_cache_matches_analytic_scalar_at_all_scales() {
        let mut cache = None;
        for (width, scale, origin) in [
            (420.0_f64, 1.0_f64, (282.0, 0.0)),
            (420.0, 1.25, (282.0, 8.0)),
            (920.0, 1.25, (32.0, 0.0)),
            (920.0, 1.5, (32.0, 0.0)),
        ] {
            let surf_width = pixel_bound((984.0 * scale).ceil());
            let surf_height = pixel_bound((280.0 * scale).ceil());
            let mut direct =
                RgbaImage::from_pixel(surf_width, surf_height, image::Rgba([0, 0, 0, 255]));
            let mut cached = direct.clone();
            paint_drop_border(&mut dash_target(&mut direct, origin, scale), width);
            paint_drop_border_cached(
                &mut dash_target(&mut cached, origin, scale),
                width,
                &mut cache,
            );
            assert_eq!(cached, direct, "{width}@{scale}");
        }
    }

    fn rich_perf_cards() -> Vec<ClipboardSearchCard> {
        use vnotch_core::clipboard::EntryId;
        let long_text = "performance benchmark clipboard history text ".repeat(14);
        let specs = [
            (1_u8, ClipboardKind::Image, "Photo.png", "", "Photos"),
            (2, ClipboardKind::Text, "Notes", long_text.as_str(), "Code"),
            (3, ClipboardKind::File, "report.pdf", "report.pdf", "Files"),
            (4, ClipboardKind::Color, "#2288EE", "#2288EE", "Palette"),
        ];
        specs
            .into_iter()
            .map(|(id, kind, title, preview, source)| {
                let mut card = ClipboardSearchCard {
                    entry: ClipboardEntry {
                        id: EntryId([id; 16]),
                        kind,
                        title: title.into(),
                        preview: preview.into(),
                        source_app: source.into(),
                        byte_size: 4096,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                if kind == ClipboardKind::File {
                    card.entry.primary_extension = ".pdf".into();
                    card.presentation.file_extension = ".pdf".into();
                    card.presentation.file_type_tag = "PDF".into();
                }
                card
            })
            .collect()
    }

    fn rich_perf_view() -> Result<MainView> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.width = 920.0;
        view.tray.data.page.cards = rich_perf_cards();
        let (jobs, queue) = crossbeam_channel::bounded(4);
        view.tray.sync_thumbnails(1.25, &jobs);
        let mut frame_bytes = vec![0_u8; 16 + 263 * 198 * 4];
        frame_bytes[0..4].copy_from_slice(&263_u32.to_le_bytes());
        frame_bytes[4..8].copy_from_slice(&198_u32.to_le_bytes());
        for px in frame_bytes[16..].as_chunks_mut::<4>().0 {
            *px = [220, 120, 40, 255];
        }
        let thumb =
            super::super::tray_image::Thumbnail::new(frame_bytes)?.fit_for_card((263, 198), 1.25);
        let _ = queue
            .try_recv()
            .unwrap()
            .slot
            .upgrade()
            .unwrap()
            .set(Some(thumb));
        Ok(view)
    }

    fn perf_draw_target(image: &mut RgbaImage) -> Target<'_> {
        let width = image.width();
        let clip = super::super::clock::Clip {
            left: 50,
            top: 0,
            right: width - 50,
            bottom: 325,
        };
        Target {
            clip,
            image,
            origin: (32.0, 0.0),
            scale: 1.25,
            opacity: 1.0,
        }
    }

    #[test]
    fn warm_tray_draw_hits_all_caches_and_completes_under_10ms() -> Result<()> {
        let mut view = rich_perf_view()?;
        let frame = view.frame(1800.0);
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut panel = TrayView::new(120, &locale)?;
        let (w, h) = (984 * 120 / 96, 416 * 120 / 96);
        let (mut first, mut second) = (RgbaImage::new(w, h), RgbaImage::new(w, h));
        panel.draw(perf_draw_target(&mut first), &view, &frame)?;
        assert!(panel.drop_border.is_some() && !panel.wrap_cache.is_empty());
        assert_eq!(panel.card_cache.len(), 4);
        let mut best = std::time::Duration::MAX;
        for _ in 0..3 {
            second.fill(0);
            let start = std::time::Instant::now();
            panel.draw(perf_draw_target(&mut second), &view, &frame)?;
            best = best.min(start.elapsed());
        }
        let budget =
            std::time::Duration::from_millis(if cfg!(debug_assertions) { 250 } else { 10 });
        assert!(best < budget, "{best:?}");
        assert_eq!(second, first);
        panel.trim_cache();
        assert!(panel.card_cache.is_empty());
        assert!(panel.wrap_cache.is_empty());
        assert!(panel.drop_border.is_none());
        assert!(panel.dust_pixels.is_empty());
        assert!(panel.hits.is_empty());
        second.fill(0);
        panel.draw(perf_draw_target(&mut second), &view, &frame)?;
        assert_eq!(second, first);
        Ok(())
    }

    #[test]
    fn hover_pin_and_scroll_in_entrance_hit_card_cache_and_stay_fast() -> Result<()> {
        let mut view = rich_perf_view()?;
        view.tray.data.page.cards[0].entry.is_pinned = true;
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut panel = TrayView::new(120, &locale)?;
        let (w, h) = (984 * 120 / 96, 416 * 120 / 96);
        let mut img = RgbaImage::new(w, h);
        let settled = view.frame(1800.0);
        panel.draw(perf_draw_target(&mut img), &view, &settled)?;
        assert_eq!(panel.card_cache.len(), 4);
        let card1 = view.tray.data.page.cards[1].entry.id;
        view.tray.set_hover(&Hit::Card(card1), 1810.0);
        view.tray.scroll_clamped((140.0, 60.0), 920.0, 1810.0);
        view.tray.step(1826.0, 920.0);
        view.tray.sync_viewport_cards(1826.0);
        let scrolling = view.frame(1826.0);
        let mut best = std::time::Duration::MAX;
        for _ in 0..3 {
            img.fill(0);
            let start = std::time::Instant::now();
            panel.draw(perf_draw_target(&mut img), &view, &scrolling)?;
            best = best.min(start.elapsed());
        }
        assert_eq!(
            panel.card_cache.len(),
            4,
            "hovered/pinned/scrolling cards must reuse cached base cards without thrashing"
        );
        let budget =
            std::time::Duration::from_millis(if cfg!(debug_assertions) { 250 } else { 10 });
        assert!(best < budget, "{best:?}");
        Ok(())
    }

    #[test]
    fn default_and_custom_accents_resolve_without_regressing_slate() {
        assert_eq!(resolve_accent("default").0, ACCENT);
        assert_eq!(resolve_accent("slate").0, ACCENT);
        assert_eq!(resolve_accent("blue").0, [139, 168, 200]);
        assert_eq!(resolve_accent("graphite").0, [158, 162, 170]);
        assert_eq!(resolve_accent("#336699").0, [0x33, 0x66, 0x99]);
    }

    #[test]
    fn in_pane_lock_panel_keeps_category_bar_interactive_and_paints_pin_dots() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data.configured = true;
        let _ = view
            .tray
            .press_at(Hit::Category("Personal".into()), Default::default(), 1800.0);
        let mut ui = Renderer::new(96, false)?;
        let frame = view.frame(1800.0);
        ui.draw(&frame, &Default::default(), &view)?;
        let panel = ui.tray.as_ref().unwrap();
        assert!(
            panel
                .hits
                .iter()
                .any(|(_, hit)| matches!(hit, Hit::Category(_)))
        );
        assert!(panel.hits.iter().any(|(_, hit)| *hit == Hit::Accept));
        assert!(panel.hits.iter().any(|(_, hit)| *hit == Hit::ForgotPin));
        Ok(())
    }

    fn striped_thumbnail() -> Result<super::super::tray_image::Thumbnail> {
        let (w, h) = (210_usize, 158_usize);
        let mut raw = vec![0_u8; 16 + w * h * 4];
        raw[0..4].copy_from_slice(&210_u32.to_le_bytes());
        raw[4..8].copy_from_slice(&158_u32.to_le_bytes());
        for (i, px) in raw[16..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = if (i % w) % 12 < 6 {
                [240, 220, 40, 255]
            } else {
                [20, 40, 220, 255]
            };
        }
        Ok(super::super::tray_image::Thumbnail::new(raw)?.fit_for_card((210, 158), 1.0))
    }

    #[test]
    fn label_morph_keeps_the_add_button_after_modal_hits_replace_the_toolbar() -> Result<()> {
        let mut tray = Tray::default();
        let mut ui = TrayView::new(120, &vnotch_core::i18n::LocaleService::new(&[]))?;
        let source = [616., 4., 28., 28.];
        ui.hits.push((source, Hit::Add));
        let _ = tray.press_at(Hit::Add, Default::default(), 10.);
        ui.track_dialog_source(&tray);
        assert_eq!(ui.dialog_source, Some(source));
        ui.hits.clear();
        let _ = tray.press_at(Hit::Cancel, Default::default(), 90.);
        ui.track_dialog_source(&tray);
        assert_eq!(ui.dialog_source, Some(source));
        tray.step(400., 920.);
        ui.track_dialog_source(&tray);
        assert!(ui.dialog_source.is_none());
        Ok(())
    }

    #[test]
    fn ct1_ct2_exiting_modals_render_without_registering_hits() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data = crate::compare::sample_cards();
        view.tray.step(1800.0, 920.0);
        let mut ui = Renderer::new(96, false)?;
        ui.draw(&view.frame(1800.0), &Default::default(), &view)?;
        let baseline = ui.surface.clone();
        let _ = view.tray.press_at(Hit::Add, Default::default(), 1800.0);
        view.tray.step(2200.0, 920.0);
        let _ = view.tray.press_at(Hit::Cancel, Default::default(), 2200.0);
        view.tray.step(2260.0, 920.0);
        ui.draw(&view.frame(2260.0), &Default::default(), &view)?;
        assert!(ui.surface != baseline);
        let hits = &ui.tray.as_ref().unwrap().hits;
        assert!(
            !hits
                .iter()
                .any(|(_, h)| *h == Hit::LabelField || *h == Hit::Accept)
        );
        view.tray.step(2450.0, 920.0);
        ui.draw(&view.frame(2450.0), &Default::default(), &view)?;
        assert_eq!(ui.surface, baseline);
        Ok(())
    }

    fn reveal_card(tray: &mut Tray, id: EntryId, text: &str, now: f64) {
        use crate::tray_store::{Command, Feedback, Reply};
        let version = tray.request(Command::Reveal(id)).version;
        let feedback = Feedback::Reveal(id, zeroize::Zeroizing::new(text.into()));
        tray.receive(
            Reply {
                version,
                data: None,
                feedback,
            },
            now,
        );
    }

    fn sensitive_media_view() -> Result<(MainView, EntryId, EntryId)> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        let mut img = rich_perf_cards().remove(0);
        let mut file = rich_perf_cards().remove(2);
        (img.entry.is_sensitive, file.entry.is_sensitive) = (true, true);
        let (img_id, file_id) = (img.entry.id, file.entry.id);
        view.tray.data.page.cards = vec![img, file];
        view.tray.sync_masks(1800.0, false)?;
        Ok((view, img_id, file_id))
    }

    #[test]
    fn ct8_sensitive_image_and_file_cards_hide_at_zero_and_blur_to_clear() -> Result<()> {
        let (mut view, img_id, file_id) = sensitive_media_view()?;
        let (jobs, queue) = crossbeam_channel::bounded(4);
        view.tray.sync_thumbnails(1.0, &jobs);
        assert!(queue.is_empty() && view.tray.viewport().mask_fade(img_id) < 1e-6);
        let mut ui = Renderer::new(96, false)?;
        ui.draw(&view.frame(1800.0), &Default::default(), &view)?;
        let masked = ui.surface.clone();
        reveal_card(&mut view.tray, img_id, "img", 1810.0);
        reveal_card(&mut view.tray, file_id, "report.pdf", 1810.0);
        view.tray.sync_thumbnails(1.0, &jobs);
        let slot = queue.try_recv().unwrap().slot.upgrade().unwrap();
        let _ = slot.set(Some(striped_thumbnail()?));
        view.tray.poll_thumbnails_at(0.0);
        view.tray.sync_masks(1880.0, false)?;
        ui.draw(&view.frame(1880.0), &Default::default(), &view)?;
        let mid = ui.surface.clone();
        view.tray.sync_masks(2200.0, false)?;
        ui.draw(&view.frame(2200.0), &Default::default(), &view)?;
        assert!(mid != masked && mid != ui.surface);
        view.tray.masks.get_mut(&img_id).unwrap().hide();
        assert!(
            view.tray
                .thumbnail(&view.tray.data.page.cards[0].entry)
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn ct8_spoiler_dust_honors_reduced_motion() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut card = rich_perf_cards().remove(2);
        card.entry.is_sensitive = true;
        let id = card.entry.id;
        view.tray.data.page.cards.push(card);
        view.tray.sync_masks(100.0, true)?;
        assert!(!view.tray.animating_masks());
        reveal_card(&mut view.tray, id, "report.pdf", 110.0);
        assert!((view.tray.viewport().mask_fade(id) - 1.0).abs() < 1e-6);
        assert!(!view.tray.animating_masks());
        Ok(())
    }

    #[test]
    fn glass_categories_keep_labels_visible_on_white() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        (view.tray.data, view.tray.width) = (crate::compare::sample_cards(), 624.0);
        let _ = view.tray.select_category_direct("Links");
        view.tray.step(1800.0, 624.0);
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut tv = TrayView::new(96, &locale)?;
        let mut img = RgbaImage::from_pixel(624, 268, image::Rgba([255; 4]));
        let f0 = view.frame(1800.0);
        let mut target = dash_target(&mut img, (0.0, 0.0), 1.0);
        target.opacity = 1.;
        tv.draw(target, &view, &f0)?;
        let pin = tv.category_slots.iter().find(|s| s.id == "Pin").unwrap();
        let x = pixel_bound(20. + pin.x + 6.);
        assert!(img.get_pixel(x, 54)[0] <= 90);
        Ok(())
    }

    #[test]
    fn sliding_solid_category_pill_renders_above_neighbor_chip_surfaces() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        (view.tray.data, view.tray.width) = (crate::compare::sample_cards(), 624.0);
        let _ = view.tray.select_category_direct("Links");
        view.tray.step(1800.0, 624.0);
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut tv = TrayView::new(96, &locale)?;
        let mut img = RgbaImage::from_pixel(624, 268, image::Rgba([0, 0, 0, 255]));
        let f0 = view.frame(1800.0);
        tv.draw(dash_target(&mut img, (0.0, 0.0), 1.0), &view, &f0)?;
        let slots = tv.category_slots.clone();
        let links_x = slots.iter().find(|s| s.id == "Links").unwrap().x;
        view.tray
            .strip
            .sync_pill(&slots, 1800.0, view.tray.motion_mode);
        let _ = view.tray.select_category_direct("Pin");
        view.tray.motion.hover = Hit::Category("Links".into());
        view.tray
            .strip
            .sync_pill(&slots, 1900.0, view.tray.motion_mode);
        view.tray.step(1945.0, 624.0);
        let pill = view.tray.strip.pill_pose();
        assert!(pill.x < links_x + 5.0 && pill.x + pill.width * pill.scale_x > links_x + 6.0);
        img.fill(0);
        let f1 = view.frame(1945.0);
        let mut t1 = dash_target(&mut img, (0.0, 0.0), 1.0);
        t1.opacity = 1.0;
        tv.draw(t1, &view, &f1)?;
        let x = pixel_bound((20.0 + links_x + 5.0).round());
        let px = img.get_pixel(x, 54).0;
        assert!(px[..3].iter().all(|&c| c >= 200), "occluded: {px:?}");
        Ok(())
    }
}

struct NumberFormat {
    decimal: String,
    separator: String,
    grouping: Vec<usize>,
}

impl NumberFormat {
    fn new(language: &str) -> Result<Self> {
        use crate::timer_view::locale_value;
        use windows_sys::Win32::Globalization::{
            LOCALE_SDECIMAL, LOCALE_SGROUPING, LOCALE_STHOUSAND,
        };
        let culture = crate::widgets::calendar_culture(language);
        let grouping = locale_value(&culture, LOCALE_SGROUPING)?;
        Ok(Self {
            decimal: locale_value(&culture, LOCALE_SDECIMAL)?,
            separator: locale_value(&culture, LOCALE_STHOUSAND)?,
            grouping: grouping
                .split(';')
                .filter(|s| !s.is_empty())
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()?,
        })
    }

    fn grouped(&self, number: i128) -> String {
        let mut digits = number.to_string();
        let mut end = digits.len();
        let mut group = 0;
        for width in self.grouping.iter().copied() {
            if width == 0 {
                while group > 0 && end > group {
                    end -= group;
                    digits.insert_str(end, &self.separator);
                }
                break;
            }
            if end <= width {
                break;
            }
            group = width;
            end -= group;
            digits.insert_str(end, &self.separator);
        }
        digits
    }
}

fn approval_message(template: &str, item: &Approval, numbers: &NumberFormat) -> String {
    let paths = &item.capture.file_paths;
    let count = if paths.len() > 3 { 2 } else { paths.len() };
    let mut names = paths
        .iter()
        .take(count)
        .filter_map(|path| std::path::Path::new(path).file_name()?.to_str())
        .collect::<Vec<_>>()
        .join(", ");
    if paths.is_empty() {
        names.push_str("Item");
    } else if paths.len() > count {
        names.push_str(" +");
        names.push_str(&(paths.len() - count).to_string());
    }
    let scaled = i128::from(item.file_bytes.max(0)) * 10;
    let units = scaled / 1_048_576;
    let fraction = scaled % 1_048_576;
    let tenths = units + i128::from(fraction > 524_288 || (fraction == 524_288 && units % 2 == 1));
    let size = format!(
        "{}{}{}",
        numbers.grouped(tenths / 10),
        numbers.decimal,
        tenths % 10
    );
    template.replace("{0:N1}", &size).replace("{1}", &names)
}

fn format_size(bytes: i64, unit: SizeUnit, template: &str, decimal: &str) -> String {
    let (divisor, suffix) = match unit {
        SizeUnit::Bytes => {
            let size = template.replace("{0}", &bytes.to_string());
            return if size == "0 bytes" {
                String::new()
            } else {
                size
            };
        }
        SizeUnit::Kb => (1024, "KB"),
        SizeUnit::Mb => (1_048_576, "MB"),
    };
    let tenths = (i128::from(bytes.max(0)) * 10 + divisor / 2) / divisor;
    if tenths % 10 == 0 {
        format!("{} {suffix}", tenths / 10)
    } else {
        format!("{}{decimal}{} {suffix}", tenths / 10, tenths % 10)
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv_mix(hash: &mut u64, bytes: &[u8]) {
    for &item in bytes {
        *hash ^= u64::from(item);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    fnv_mix(&mut hash, bytes);
    hash
}

fn fnv_bounded_bytes(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    fnv_mix(&mut hash, &bytes.len().to_le_bytes());
    let head = bytes.len().min(512);
    fnv_mix(&mut hash, &bytes[..head]);
    if bytes.len() > 512 {
        fnv_mix(&mut hash, &bytes[bytes.len() - 64..]);
    }
    hash
}

fn card_content_hash(card: &ClipboardSearchCard) -> u64 {
    let entry = &card.entry;
    let meta = &card.presentation;
    let mut hash = FNV_OFFSET;
    let unit_tag = match meta.size_unit {
        SizeUnit::Bytes => 0,
        SizeUnit::Kb => 1,
        SizeUnit::Mb => 2,
    };
    let flags = [
        u8::try_from(entry.kind as i32).unwrap_or(0),
        u8::from(entry.is_pinned),
        u8::from(entry.is_personal),
        unit_tag,
    ];
    fnv_mix(&mut hash, &flags);
    fnv_mix(&mut hash, &entry.byte_size.to_le_bytes());
    fnv_mix(&mut hash, &entry.file_count.to_le_bytes());
    fnv_mix(&mut hash, &meta.badge_argb.to_le_bytes());
    fnv_mix(
        &mut hash,
        &fnv_bounded_bytes(entry.preview.as_bytes()).to_le_bytes(),
    );
    for field in [
        entry.title.as_str(),
        entry.source_app.as_str(),
        entry.source_executable.as_str(),
        entry.primary_extension.as_str(),
        meta.file_extension.as_str(),
        meta.file_type_tag.as_str(),
    ] {
        fnv_mix(&mut hash, field.as_bytes());
        fnv_mix(&mut hash, &[0xff]);
    }
    hash
}

struct DashPixel {
    col: u16,
    row: u16,
    coverage: f64,
}

struct DropBorderCache {
    width_tenths: u32,
    scale_bits: u64,
    frac_x_bits: u64,
    frac_y_bits: u64,
    pixels: Vec<DashPixel>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct WrapCacheKey {
    id: EntryId,
    hash: u64,
    width_px: u32,
    size_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CardCacheKey {
    id: EntryId,
    content_hash: u64,
    scale_bits: u64,
    flags: u8,
    photo_rev: u64,
    source_rev: u64,
    file_rev: u64,
}

fn lru_insert<K: Eq + std::hash::Hash + Copy, V>(
    map: &mut HashMap<K, (u64, V)>,
    (clock, limit): (&mut u64, usize),
    (key, value): (K, V),
) {
    *clock = clock.wrapping_add(1);
    if map.len() >= limit
        && !map.contains_key(&key)
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (stamp, _))| *stamp)
            .map(|(&k, _)| k)
    {
        map.remove(&oldest);
    }
    map.insert(key, (*clock, value));
}

fn sample_rgba_bilinear(atlas: &RgbaImage, norm_x: f64, norm_y: f64) -> [u8; 4] {
    let (width, height) = (atlas.width(), atlas.height());
    if width == 0 || height == 0 || !(0.0..=1.0).contains(&norm_x) || !(0.0..=1.0).contains(&norm_y)
    {
        return [0; 4];
    }
    let pos_x = (f64::from(width) * norm_x - 0.5).clamp(0.0, f64::from(width - 1));
    let pos_y = (f64::from(height) * norm_y - 0.5).clamp(0.0, f64::from(height - 1));
    let left = pixel_bound(pos_x.floor()).min(width - 1);
    let top = pixel_bound(pos_y.floor()).min(height - 1);
    let right = (left + 1).min(width - 1);
    let bottom = (top + 1).min(height - 1);
    let (weight_x, weight_y) = (pos_x - f64::from(left), pos_y - f64::from(top));
    let corners = [
        atlas.get_pixel(left, top).0,
        atlas.get_pixel(right, top).0,
        atlas.get_pixel(left, bottom).0,
        atlas.get_pixel(right, bottom).0,
    ];
    std::array::from_fn(|ch| {
        let upper =
            f64::from(corners[0][ch]) * (1.0 - weight_x) + f64::from(corners[1][ch]) * weight_x;
        let lower =
            f64::from(corners[2][ch]) * (1.0 - weight_x) + f64::from(corners[3][ch]) * weight_x;
        byte(upper * (1.0 - weight_y) + lower * weight_y)
    })
}

struct ScaledAppStrip {
    side: u32,
    count: u32,
    strip: RgbaImage,
}

impl ScaledAppStrip {
    fn new(atlas: &RgbaImage, side: u32) -> Self {
        let cell = atlas.height();
        let count = atlas.width().checked_div(cell).unwrap_or(0);
        if side == 0 || count == 0 {
            return Self {
                side,
                count: 0,
                strip: RgbaImage::new(0, 0),
            };
        }
        let mut strip = RgbaImage::new(side * count, side);
        let total_w = f64::from(atlas.width());
        let cell_f = f64::from(cell);
        let side_f = f64::from(side);
        for idx in 0..count {
            let start = f64::from(idx) * cell_f;
            for row in 0..side {
                let norm_y = (f64::from(row) + 0.5) / side_f;
                for col in 0..side {
                    let norm_x = (start + ((f64::from(col) + 0.5) / side_f) * cell_f) / total_w;
                    let px = sample_rgba_bilinear(atlas, norm_x, norm_y);
                    strip.put_pixel(idx * side + col, row, image::Rgba(px));
                }
            }
        }
        Self { side, count, strip }
    }

    fn blit(&self, target: &mut Target<'_>, index: u32, (origin_x, origin_y): (u32, u32)) {
        let src_base = index * self.side;
        let col_start = target.clip.left.saturating_sub(origin_x).min(self.side);
        let col_end = target
            .clip
            .right
            .min(target.image.width())
            .saturating_sub(origin_x)
            .min(self.side);
        let row_start = target.clip.top.saturating_sub(origin_y).min(self.side);
        let row_end = target
            .clip
            .bottom
            .min(target.image.height())
            .saturating_sub(origin_y)
            .min(self.side);
        for row in row_start..row_end {
            for col in col_start..col_end {
                let [red, green, blue, alpha] = self.strip.get_pixel(src_base + col, row).0;
                if alpha > 0 {
                    target.blend(
                        (origin_x + col, origin_y + row),
                        [red, green, blue],
                        f64::from(alpha) / 255.0,
                    );
                }
            }
        }
    }
}

fn load_tray_icons() -> Result<GrayImage> {
    let icons = image::load_from_memory(include_bytes!("tray-icons.png"))?.into_rgba8();
    Ok(GrayImage::from_fn(icons.width(), icons.height(), |x, y| {
        let (u, v) = if (2320..2400).contains(&x) && y < 80 {
            (2320 + (x - 2320) * 6 / 5, y * 6 / 5)
        } else {
            (x, y)
        };
        image::Luma([icons.get_pixel(u, v)[3]])
    }))
}

fn load_tray_labels(locale: &vnotch_core::i18n::LocaleService) -> Labels {
    locale
        .keys_for_language("en")
        .into_iter()
        .filter(|key| key.starts_with("clipboard."))
        .map(|key| {
            let label = locale.get(&key);
            (key, label)
        })
        .collect()
}

static TRAY_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static TRAY_APP_ICONS: std::sync::OnceLock<RgbaImage> = std::sync::OnceLock::new();

fn tray_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = TRAY_ICONS.get() {
        return Ok(icons);
    }
    let decoded = load_tray_icons()?;
    Ok(TRAY_ICONS.get_or_init(|| decoded))
}

fn tray_app_icons() -> Result<&'static RgbaImage> {
    if let Some(icons) = TRAY_APP_ICONS.get() {
        return Ok(icons);
    }
    let decoded = image::load_from_memory(include_bytes!("tray-app-icons.png"))?.into_rgba8();
    Ok(TRAY_APP_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    TRAY_ICONS.get().is_some() || TRAY_APP_ICONS.get().is_some()
}

struct TrayAssets {
    app_icons: &'static RgbaImage,
    app_icons_20: ScaledAppStrip,
    app_icons_24: ScaledAppStrip,
    numbers: NumberFormat,
    icons: &'static GrayImage,
    labels: Labels,
}

impl TrayAssets {
    fn load(dpi: u32, culture: &str, labels: Labels) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let app_icons = tray_app_icons()?;
        let app_icons_20 = ScaledAppStrip::new(app_icons, pixel_bound((20.0 * scale).round()));
        let app_icons_24 = ScaledAppStrip::new(app_icons, pixel_bound((24.0 * scale).round()));
        Ok(Self {
            app_icons,
            app_icons_20,
            app_icons_24,
            numbers: NumberFormat::new(culture)?,
            icons: tray_icons()?,
            labels,
        })
    }
}

pub struct TrayView {
    dpi: u32,
    culture: String,
    pending_labels: Option<Labels>,
    dust_pixels: Vec<u32>,
    drop_border: Option<DropBorderCache>,
    wrap_cache: HashMap<WrapCacheKey, (u64, Vec<String>)>,
    card_cache: HashMap<CardCacheKey, (u64, RgbaImage)>,
    cache_clock: u64,
    font: Font,
    semibold: Font,
    medium: Font,
    regular: Font,
    assets: Option<TrayAssets>,
    hits: Vec<(Rect, Hit)>,
    dialog_source: Option<Rect>,
    pub category_slots: Vec<CategorySlotGeom>,
    pub category_width: f64,
    pub search_rect: Rect,
    pub modal_field_rect: Rect,
    pub search_edge_mask: u8,
}

impl TrayView {
    pub fn new(dpi: u32, locale: &vnotch_core::i18n::LocaleService) -> Result<Self> {
        Ok(Self {
            dpi,
            culture: locale.current_culture(),
            pending_labels: Some(load_tray_labels(locale)),
            dust_pixels: Vec::new(),
            drop_border: None,
            wrap_cache: HashMap::new(),
            card_cache: HashMap::new(),
            cache_clock: 0,
            font: Font::display(dpi, Weight::Bold)?,
            semibold: Font::display(dpi, Weight::Semibold)?,
            medium: Font::display(dpi, Weight::Medium)?,
            regular: Font::display(dpi, Weight::Regular)?,
            assets: None,
            hits: Vec::new(),
            dialog_source: None,
            category_slots: Vec::new(),
            category_width: 0.0,
            search_rect: [0.0; 4],
            modal_field_rect: [0.0; 4],
            search_edge_mask: 0,
        })
    }

    pub fn invalidate_theme(&mut self) {
        self.card_cache.clear();
        self.drop_border = None;
    }

    pub fn trim_cache(&mut self) {
        self.card_cache.clear();
        self.card_cache.shrink_to_fit();
        self.wrap_cache.clear();
        self.wrap_cache.shrink_to_fit();
        self.drop_border = None;
        self.dust_pixels.clear();
        self.dust_pixels.shrink_to_fit();
        self.hits.clear();
        self.hits.shrink_to_fit();
    }

    pub fn text_byte_at(&mut self, text: &str, (em, rel_x): (f32, f64), scale: f64) -> usize {
        if rel_x <= 0.0 || text.is_empty() {
            return 0;
        }
        let mut prev_x = 0.0;
        for (idx, ch) in text.char_indices() {
            let end = idx + ch.len_utf8();
            let cur_x = self
                .font
                .label(&text[..end], em)
                .map_or(prev_x, |l| l.advance / scale.max(0.5));
            if rel_x < f64::midpoint(prev_x, cur_x) {
                return idx;
            }
            prev_x = cur_x;
        }
        text.len()
    }

    pub fn hit(&self, (x, y): (f64, f64)) -> Hit {
        self.hits
            .iter()
            .rev()
            .find(|([left, top, w, h], _)| {
                (*left..left + w).contains(&x) && (*top..top + h).contains(&y)
            })
            .map_or(Hit::Background, |(_, hit)| hit.clone())
    }

    pub fn category_pills(&self) -> Vec<(Rect, String)> {
        self.hits
            .iter()
            .filter_map(|(rect, hit)| match hit {
                Hit::Category(name) => Some((*rect, name.clone())),
                _ => None,
            })
            .collect()
    }

    fn draw_panel<'a>(
        &'a mut self,
        target: Target<'a>,
        view: &'a crate::motion::MainView,
    ) -> Result<Panel<'a>> {
        let assets = self.assets.as_ref().ok_or("Missing tray assets")?;
        let (accent, _) = resolve_accent(&view.settings.accent_color);
        let tray = &view.tray;
        Ok(Panel {
            canvas: Canvas {
                target,
                font: &mut self.font,
            },
            tray,
            viewport: tray.viewport(),
            chrome: tray.fx.chrome.display_pose(
                (tray.search, !tray.filter.query.is_empty()),
                tray.motion_mode,
            ),
            modal: tray.dialogs.pose(&tray.overlay, tray.motion_mode),
            dialog_source: self.dialog_source,
            semibold: &mut self.semibold,
            medium: &mut self.medium,
            regular: &mut self.regular,
            assets,
            caches: TrayCaches {
                dust_pixels: &mut self.dust_pixels,
                drop_border: &mut self.drop_border,
                wrap_cache: &mut self.wrap_cache,
                card_cache: &mut self.card_cache,
                cache_clock: &mut self.cache_clock,
            },
            hits: &mut self.hits,
            category_slots: &mut self.category_slots,
            search_rect: &mut self.search_rect,
            modal_field_rect: &mut self.modal_field_rect,
            search_edge_mask: &mut self.search_edge_mask,
            accent,
            blur_effects: view.settings.enable_blur_effects,
            liquid_glass: Self::liquid_style(view),
        })
    }

    fn liquid_style(view: &crate::motion::MainView) -> bool {
        view.settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
    }

    fn track_dialog_source(&mut self, tray: &Tray) {
        let trigger = match &tray.overlay {
            Overlay::Label(_) => Hit::Add,
            Overlay::Confirm(_, true) => Hit::Empty,
            Overlay::Confirm(_, false) => Hit::Delete,
            Overlay::ResetPersonal(_) => Hit::ForgotPin,
            _ => {
                let modal = &tray.dialogs.modal;
                if modal.label_exiting().is_none()
                    && modal.confirm_exiting().is_none()
                    && modal.reset_exiting().is_none()
                {
                    self.dialog_source = None;
                }
                return;
            }
        };
        if let Some((area, _)) = self.hits.iter().rev().find(|(_, hit)| *hit == trigger) {
            self.dialog_source = Some(*area);
        }
    }

    fn prepare_draw(&mut self) -> Result<()> {
        self.hits.clear();
        self.category_slots.clear();
        self.search_edge_mask = 0;
        if self.assets.is_none() {
            let labels = self.pending_labels.take().unwrap_or_default();
            self.assets = Some(TrayAssets::load(self.dpi, &self.culture, labels)?);
        }
        Ok(())
    }

    pub fn draw(
        &mut self,
        target: Target<'_>,
        view: &crate::motion::MainView,
        frame: &Frame,
    ) -> Result<()> {
        self.track_dialog_source(&view.tray);
        self.prepare_draw()?;
        let mut panel = self.draw_panel(target, view)?;
        self.category_width = panel.paint_page(frame, &view.settings.accent_color)?;
        Ok(())
    }
}

struct TrayCaches<'a> {
    dust_pixels: &'a mut Vec<u32>,
    drop_border: &'a mut Option<DropBorderCache>,
    wrap_cache: &'a mut HashMap<WrapCacheKey, (u64, Vec<String>)>,
    card_cache: &'a mut HashMap<CardCacheKey, (u64, RgbaImage)>,
    cache_clock: &'a mut u64,
}

impl TrayCaches<'_> {
    fn reborrow(&mut self) -> TrayCaches<'_> {
        TrayCaches {
            dust_pixels: self.dust_pixels,
            drop_border: self.drop_border,
            wrap_cache: self.wrap_cache,
            card_cache: self.card_cache,
            cache_clock: self.cache_clock,
        }
    }
}

struct Panel<'a> {
    canvas: Canvas<'a>,
    tray: &'a Tray,
    viewport: CardViewport<'a>,
    chrome: ChromePose,
    modal: ModalPose,
    dialog_source: Option<Rect>,
    semibold: &'a mut Font,
    medium: &'a mut Font,
    regular: &'a mut Font,
    assets: &'a TrayAssets,
    caches: TrayCaches<'a>,
    hits: &'a mut Vec<(Rect, Hit)>,
    category_slots: &'a mut Vec<CategorySlotGeom>,
    search_rect: &'a mut Rect,
    modal_field_rect: &'a mut Rect,
    search_edge_mask: &'a mut u8,
    accent: Color,
    blur_effects: bool,
    liquid_glass: bool,
}

fn extract_region(image: &RgbaImage, clip: super::clock::Clip, (w, h): (u32, u32)) -> Vec<u8> {
    let stride = image.width() as usize * 4;
    let left = clip.left as usize * 4;
    let row_bytes = w as usize * 4;
    let mut pixels = Vec::with_capacity(row_bytes * h as usize);
    for row in clip.top..clip.top + h {
        let start = row as usize * stride + left;
        pixels.extend_from_slice(&image.as_raw()[start..start + row_bytes]);
    }
    pixels
}

fn write_region_rgb(
    image: &mut RgbaImage,
    clip: super::clock::Clip,
    (w, h): (u32, u32),
    pixels: &[u8],
) {
    let chunks = pixels.as_chunks::<4>().0;
    for (row, line) in (clip.top..clip.top + h).zip(chunks.chunks_exact(w as usize)) {
        for (col, src) in (clip.left..clip.left + w).zip(line) {
            image.get_pixel_mut(col, row).0[..3].copy_from_slice(&src[..3]);
        }
    }
}

fn blur_region(image: &mut RgbaImage, clip: super::clock::Clip, scale: f64) -> Result<()> {
    blur_region_radius(image, clip, 6.0, scale)
}

fn run_box_blur(
    pixels: &mut [u8],
    scratch: &mut [u8],
    (wi, hi): (i32, i32),
    radii: [i32; 3],
) -> Result<()> {
    for radius in radii {
        if radius > 0 {
            box_blur_horizontal(pixels, scratch, [wi, hi, radius])?;
            box_blur_vertical(scratch, pixels, [wi, hi, radius])?;
        }
    }
    Ok(())
}

fn blur_region_radius(
    image: &mut RgbaImage,
    clip: super::clock::Clip,
    radius_dip: f64,
    scale: f64,
) -> Result<()> {
    let w = clip.right.min(image.width()).saturating_sub(clip.left);
    let h = clip.bottom.min(image.height()).saturating_sub(clip.top);
    if w == 0 || h == 0 || radius_dip <= 0.0 {
        return Ok(());
    }
    let mut radii = [0; 3];
    gaussian_box_radii((radius_dip * scale) / 3.0, 3, &mut radii)?;
    if radii.iter().all(|&radius| radius <= 0) {
        return Ok(());
    }
    let mut pixels = extract_region(image, clip, (w, h));
    let mut scratch = vec![0u8; pixels.len()];
    let dims = (i32::try_from(w)?, i32::try_from(h)?);
    let result = run_box_blur(&mut pixels, &mut scratch, dims, radii);
    if result.is_ok() {
        write_region_rgb(image, clip, (w, h), &pixels);
    }
    pixels.zeroize();
    scratch.zeroize();
    result
}

fn blurred_sensitive_photo(
    photo: &image::ImageBuffer<image::Rgba<u8>, &[u8]>,
    blur_dip: f64,
    scale: f64,
) -> Result<RgbaImage> {
    let mut copy = RgbaImage::from_raw(photo.width(), photo.height(), photo.as_raw().to_vec())
        .ok_or("invalid thumbnail dimensions")?;
    let clip = super::clock::Clip {
        left: 0,
        top: 0,
        right: copy.width(),
        bottom: copy.height(),
    };
    if let Err(err) = blur_region_radius(&mut copy, clip, blur_dip, scale) {
        copy.as_mut().zeroize();
        return Err(err);
    }
    Ok(copy)
}

fn prepare_sensitive_photo(
    entry: &ClipboardEntry,
    thumb: Option<&super::tray_image::Thumbnail>,
    (reveal, scale): (f64, f64),
) -> Result<Option<RgbaImage>> {
    if !entry.is_sensitive || entry.kind != ClipboardKind::Image {
        return Ok(None);
    }
    let blur = 18.0 * (1.0 - reveal);
    if blur <= 0.25 {
        return Ok(None);
    }
    match thumb.and_then(super::tray_image::Thumbnail::pixels) {
        Some(src) => Ok(Some(blurred_sensitive_photo(&src, blur, scale)?)),
        None => Ok(None),
    }
}

fn card_style(pose: CardPose) -> CardStyle {
    CardStyle {
        highlight: 12.0 * pose.hover * (1.0 - pose.select) + 24.0 * pose.select,
        rim_boost: (44.0 / 255.0) * pose.hover + (30.0 / 255.0) * pose.select,
        scale: 1.0,
    }
}

fn card_color_swatch(entry: &ClipboardEntry) -> Option<Color> {
    if entry.kind != ClipboardKind::Color || entry.is_sensitive {
        return None;
    }
    vnotch_core::clipboard::classifier::try_parse_color(&entry.preview).map(|argb| {
        let [alpha, red, green, blue] = argb.to_be_bytes();
        tint([0; 3], [red, green, blue], f64::from(alpha) / 255.0)
    })
}

fn dim_region(image: &mut RgbaImage, clip: super::clock::Clip, factor: f64) {
    let x1 = clip.right.min(image.width());
    let y1 = clip.bottom.min(image.height());
    for row in clip.top..y1 {
        for col in clip.left..x1 {
            let dst = image.get_pixel_mut(col, row);
            for channel in &mut dst.0[..3] {
                *channel = byte(f64::from(*channel) * factor);
            }
        }
    }
}

fn card_light(y: f64, image: bool) -> f64 {
    let t = y / 158.0;
    let shade = if !image {
        0.0
    } else if t < 0.32 {
        85.0 * (1.0 - t / 0.32)
    } else {
        144.0 * ((t - 0.58) / 0.42).clamp(0.0, 1.0)
    };
    let foot = ((y - 110.0) / 48.0).clamp(0.0, 1.0);
    let footer = if foot < 0.35 {
        230.0 * foot / 0.35
    } else {
        230.0 + 15.0 * (foot - 0.35) / 0.65
    };
    (1.0 - shade / 255.0) * (1.0 - footer / 255.0)
}

#[derive(Clone, Copy)]
struct CardStyle {
    highlight: f64,
    rim_boost: f64,
    scale: f64,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    reason = "Composite the rounded clip, photo, card rim and footer in one pass over the visible pixels"
)]
fn paint_media(target: &mut Target<'_>, (x, y): (f64, f64), fill: &CardFill<'_>, style: CardStyle) {
    let scale = target.scale;
    let unit = (style.scale - 1.0).abs() <= f64::EPSILON;
    let eff = scale * style.scale;
    let left = (target.origin.0 + x) * scale;
    let top = (target.origin.1 + y) * scale;
    let direct_photo = unit && fill.direct && left.fract().abs() < 1e-4 && top.fract().abs() < 1e-4;
    let base_x = pixel_bound(left.round());
    let base_y = pixel_bound(top.round());
    let first = (left as u32).max(target.clip.left);
    let last = ((left + 210.0 * scale).ceil() as u32).min(target.clip.right);
    let rows = (top as u32).max(target.clip.top)
        ..((top + 158.0 * scale).ceil() as u32).min(target.clip.bottom);
    let (fitted_width, fitted_height) = fill.photo.as_ref().map_or((210.0, 158.0), |photo| {
        let width = f64::from(photo.width());
        let height = f64::from(photo.height());
        let fit = (210.0 / width).max(158.0 / height);
        (width * fit, height * fit)
    });
    for row in rows {
        let raw_y = (f64::from(row) + 0.5 - top) / scale;
        let py = if unit {
            raw_y
        } else {
            79.0 + (raw_y - 79.0) / style.scale
        };
        let dy = (py - 79.0).abs() - 67.0;
        let v = (0.5 + (py - 79.0) / fitted_height).clamp(0.0, 1.0) as f32;
        let light = card_light(py, fill.photo.is_some());
        let rim = ((102.0 - 22.0 * (py / (158.0 * 0.45)).clamp(0.0, 1.0)) / 255.0
            + style.rim_boost)
            .min(1.0);
        let background = if py < 86.9 {
            tint([40; 3], [27; 3], py / 86.9)
        } else {
            tint([27; 3], [20; 3], (py - 86.9) / 71.1)
        };
        for col in first..last {
            let raw_x = (f64::from(col) + 0.5 - left) / scale;
            let px = if unit {
                raw_x
            } else {
                105.0 + (raw_x - 105.0) / style.scale
            };
            let dx = (px - 105.0).abs() - 93.0;
            let edge = 12.0
                - if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy)
                } else {
                    dx.max(dy)
                };
            let coverage = (edge * eff + 0.5).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let base = if let Some(photo) = &fill.photo {
                let pixel = if direct_photo
                    && col >= base_x
                    && row >= base_y
                    && col - base_x < photo.width()
                    && row - base_y < photo.height()
                {
                    photo.get_pixel(col - base_x, row - base_y).0
                } else {
                    let u = (0.5 + (px - 105.0) / fitted_width).clamp(0.0, 1.0) as f32;
                    image::imageops::sample_bilinear(photo, u, v).map_or([0; 4], |sample| sample.0)
                };
                let photo_a = (f64::from(pixel[3]) / 255.0) * fill.photo_alpha.clamp(0.0, 1.0);
                let remaining = 1.0 - photo_a;
                std::array::from_fn(|i| {
                    super::render::byte(
                        f64::from(pixel[i]) * fill.photo_alpha.clamp(0.0, 1.0)
                            + f64::from(background[i]) * remaining,
                    )
                })
            } else {
                fill.solid.unwrap_or(background)
            };
            let stroke = rim * ((1.2 - edge) * eff + 0.5).clamp(0.0, 1.0);
            let white = 1.0 - (1.0 - stroke) * (1.0 - style.highlight / 255.0);
            let ink = base.map(|value| {
                super::render::byte(f64::from(value) * light * (1.0 - white) + 255.0 * white)
            });
            target.blend((col, row), ink, coverage);
        }
    }
}

struct RoundedDash {
    cx: f64,
    cy: f64,
    hx: f64,
    hy: f64,
    radius: f64,
    perimeter: f64,
}

impl RoundedDash {
    fn new(width: f64) -> Self {
        let hx = (width - 56.0).max(0.0) * 0.5;
        let hy = 72.0;
        let radius = 17.0;
        let perimeter = 4.0 * hx + 4.0 * hy + std::f64::consts::TAU * radius;
        Self {
            cx: width * 0.5,
            cy: 168.0,
            hx,
            hy,
            radius,
            perimeter,
        }
    }

    fn sample_coverage(&self, px: f64, py: f64, scale: f64) -> f64 {
        let (lx, ly) = (px - self.cx, py - self.cy);
        let (qx, qy) = (lx.abs() - self.hx, ly.abs() - self.hy);
        let sd = if qx > 0.0 && qy > 0.0 {
            qx.hypot(qy)
        } else {
            qx.max(qy)
        } - self.radius;
        let stroke = ((1.0 - sd.abs()) * scale + 0.5).clamp(0.0, 1.0);
        if stroke <= 0.0 {
            return 0.0;
        }
        let (arc_s, curved) = self.arc_position((lx, ly), (qx, qy));
        let arc_scale = if curved {
            ((self.radius + sd) / self.radius).max(0.5)
        } else {
            1.0
        };
        let dash_d = dash_signed_distance(arc_s, self.perimeter);
        stroke * (dash_d * arc_scale * scale + 0.5).clamp(0.0, 1.0)
    }

    fn arc_position(&self, local: (f64, f64), q: (f64, f64)) -> (f64, bool) {
        if q.0 > 0.0 && q.1 > 0.0 {
            (self.corner_arc(local, q), true)
        } else {
            (self.edge_arc(local, q), false)
        }
    }

    fn corner_arc(&self, (lx, ly): (f64, f64), (qx, qy): (f64, f64)) -> f64 {
        let arc = self.radius * std::f64::consts::FRAC_PI_2;
        let (sw, sh) = (2.0 * self.hx, 2.0 * self.hy);
        if lx < 0.0 && ly < 0.0 {
            self.radius * qy.atan2(qx)
        } else if lx >= 0.0 && ly < 0.0 {
            arc + sw + self.radius * qx.atan2(qy)
        } else if lx >= 0.0 {
            2.0 * arc + sw + sh + self.radius * qy.atan2(qx)
        } else {
            3.0 * arc + 2.0 * sw + sh + self.radius * qx.atan2(qy)
        }
    }

    fn edge_arc(&self, (lx, ly): (f64, f64), (qx, qy): (f64, f64)) -> f64 {
        let arc = self.radius * std::f64::consts::FRAC_PI_2;
        let (sw, sh) = (2.0 * self.hx, 2.0 * self.hy);
        if qy >= qx {
            if ly < 0.0 {
                arc + (lx + self.hx).clamp(0.0, sw)
            } else {
                3.0 * arc + sw + sh + (self.hx - lx).clamp(0.0, sw)
            }
        } else if lx >= 0.0 {
            2.0 * arc + sw + (ly + self.hy).clamp(0.0, sh)
        } else {
            4.0 * arc + 2.0 * sw + sh + (self.hy - ly).clamp(0.0, sh)
        }
    }
}

fn dash_signed_distance(distance: f64, perimeter: f64) -> f64 {
    const DASH: f64 = 10.0;
    const PERIOD: f64 = 18.0;
    let rem = perimeter.rem_euclid(PERIOD);
    if rem < DASH {
        let tail = perimeter - rem;
        if distance <= DASH {
            return (distance + rem).min(DASH - distance);
        }
        if distance >= tail {
            return (distance - tail).min(perimeter - distance + DASH);
        }
    } else {
        let last_end = perimeter - (rem - DASH);
        if distance >= last_end {
            return -(distance - last_end).min(perimeter - distance);
        }
    }
    let phase = distance.rem_euclid(PERIOD);
    let centered = (phase + (PERIOD - DASH) * 0.5).rem_euclid(PERIOD) - PERIOD * 0.5;
    DASH * 0.5 - centered.abs()
}

#[cfg(test)]
fn paint_dash_span(
    target: &mut Target<'_>,
    shape: &RoundedDash,
    row: u32,
    cols: std::ops::Range<u32>,
) {
    let scale = target.scale;
    let py = (f64::from(row) + 0.5) / scale - target.origin.1;
    for col in cols {
        let px = (f64::from(col) + 0.5) / scale - target.origin.0;
        let coverage = shape.sample_coverage(px, py, scale);
        if coverage > 0.0 {
            target.blend((col, row), [116; 3], coverage);
        }
    }
}

impl DropBorderCache {
    fn matches(&self, width_tenths: u32, scale_bits: u64, frac: (u64, u64)) -> bool {
        self.width_tenths == width_tenths
            && self.scale_bits == scale_bits
            && self.frac_x_bits == frac.0
            && self.frac_y_bits == frac.1
    }

    fn collect_span(
        &mut self,
        shape: &RoundedDash,
        (row, scale): (u32, f64),
        (cols, frac): (std::ops::Range<u32>, (f64, f64)),
    ) {
        let Ok(row_u16) = u16::try_from(row) else {
            return;
        };
        let py = (f64::from(row) + 0.5 - frac.1) / scale;
        for col in cols {
            let px = (f64::from(col) + 0.5 - frac.0) / scale;
            let coverage = shape.sample_coverage(px, py, scale);
            if coverage > 0.0
                && let Ok(col_u16) = u16::try_from(col)
            {
                self.pixels.push(DashPixel {
                    col: col_u16,
                    row: row_u16,
                    coverage,
                });
            }
        }
    }

    fn rebuild(&mut self, width: f64, scale: f64, frac: (f64, f64)) {
        self.width_tenths = pixel_bound((width * 10.0).round());
        self.scale_bits = scale.to_bits();
        self.frac_x_bits = frac.0.to_bits();
        self.frac_y_bits = frac.1.to_bits();
        self.pixels.clear();
        let shape = RoundedDash::new(width);
        let x0 = pixel_bound((9.0 * scale + frac.0).floor());
        let x1 = pixel_bound(((width - 9.0) * scale + frac.0).ceil());
        let y0 = pixel_bound((77.0 * scale + frac.1).floor());
        let y1 = pixel_bound((259.0 * scale + frac.1).ceil());
        let inner_left = pixel_bound((28.0 * scale + frac.0).ceil()).clamp(x0, x1);
        let inner_right =
            pixel_bound(((width - 28.0) * scale + frac.0).floor()).clamp(inner_left, x1);
        for row in y0..y1 {
            let py = (f64::from(row) + 0.5 - frac.1) / scale;
            if (py - shape.cy).abs() < shape.hy + shape.radius - 2.5 {
                self.collect_span(&shape, (row, scale), (x0..inner_left, frac));
                self.collect_span(&shape, (row, scale), (inner_right..x1, frac));
            } else {
                self.collect_span(&shape, (row, scale), (x0..x1, frac));
            }
        }
    }

    fn blit(&self, target: &mut Target<'_>, origin_px: (i32, i32)) {
        for item in &self.pixels {
            let col = origin_px.0 + i32::from(item.col);
            let row = origin_px.1 + i32::from(item.row);
            if let (Ok(px), Ok(py)) = (u32::try_from(col), u32::try_from(row)) {
                target.blend((px, py), [116; 3], item.coverage);
            }
        }
    }
}

fn paint_drop_border_cached(
    target: &mut Target<'_>,
    width: f64,
    slot: &mut Option<DropBorderCache>,
) {
    if target.opacity <= 0.0 || width <= 56.0 {
        return;
    }
    let scale = target.scale;
    let ox = vnotch_core::platform::round_to_i32_ties_even((target.origin.0 * scale).floor());
    let oy = vnotch_core::platform::round_to_i32_ties_even((target.origin.1 * scale).floor());
    let frac = (
        (target.origin.0 * scale - f64::from(ox)) + 0.0,
        (target.origin.1 * scale - f64::from(oy)) + 0.0,
    );
    let width_tenths = pixel_bound((width * 10.0).round());
    let scale_bits = scale.to_bits();
    let frac_bits = (frac.0.to_bits(), frac.1.to_bits());
    let cache = slot.get_or_insert_with(|| DropBorderCache {
        width_tenths: 0,
        scale_bits: 0,
        frac_x_bits: 0,
        frac_y_bits: 0,
        pixels: Vec::new(),
    });
    if !cache.matches(width_tenths, scale_bits, frac_bits) {
        cache.rebuild(width, scale, frac);
    }
    cache.blit(target, (ox, oy));
}

#[cfg(test)]
fn paint_drop_border(target: &mut Target<'_>, width: f64) {
    if target.opacity <= 0.0 || width <= 56.0 {
        return;
    }
    let shape = RoundedDash::new(width);
    let scale = target.scale;
    let x0 = pixel_bound(((target.origin.0 + 9.0) * scale).floor()).max(target.clip.left);
    let x1 = pixel_bound(((target.origin.0 + width - 9.0) * scale).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound(((target.origin.1 + 77.0) * scale).floor()).max(target.clip.top);
    let y1 = pixel_bound(((target.origin.1 + 259.0) * scale).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    let inner_left = pixel_bound(((target.origin.0 + 28.0) * scale).ceil()).clamp(x0, x1);
    let inner_right =
        pixel_bound(((target.origin.0 + width - 28.0) * scale).floor()).clamp(inner_left, x1);
    for row in y0..y1 {
        let py = (f64::from(row) + 0.5) / scale - target.origin.1;
        if (py - shape.cy).abs() < shape.hy + shape.radius - 2.5 {
            paint_dash_span(target, &shape, row, x0..inner_left);
            paint_dash_span(target, &shape, row, inner_right..x1);
        } else {
            paint_dash_span(target, &shape, row, x0..x1);
        }
    }
}

pub(crate) use crate::dialogs::scaled_rect;

fn scaled_rect_anchored(
    [x, y, width, height]: Rect,
    (sx, sy): (f64, f64),
    (ax, ay): (f64, f64),
) -> Rect {
    let new_w = width * sx;
    let new_h = height * sy;
    [
        x + (width - new_w) * ax,
        y + (height - new_h) * ay,
        new_w,
        new_h,
    ]
}

pub(crate) fn paint_search_field(
    canvas: &mut Canvas<'_>,
    field: Rect,
    (accent, glow, glass): (Color, f64, bool),
) {
    let [x, y, width, height] = field;
    let radius = height * 0.5;
    let rim = tint([44; 3], accent, glow);
    let fill = tint([19; 3], [30, 31, 36], glow * 0.65);
    if glass {
        canvas.glass_box(field, radius, (GLASS_READING_SHADE, 0.));
        canvas.glass_outline(field, radius, rim);
    } else {
        canvas.group(field, |canvas| {
            canvas.fill(field, radius, rim);
            canvas.fill([x + 1., y + 1., width - 2., height - 2.], radius - 1., fill);
        });
    }
}

pub(crate) fn paint_toolbar_hover(canvas: &mut Canvas<'_>, area: Rect, hover: f64) {
    if hover > 0.001 {
        let opacity = canvas.target.opacity;
        canvas.target.opacity *= hover;
        paint_glass_pill(canvas, area, area[3] * 0.5, [30; 3]);
        canvas.target.opacity = opacity;
    }
}

fn paint_modal_box(
    canvas: &mut Canvas<'_>,
    (frame, radius): (Rect, f64),
    rim: (Color, Color, Color),
    glass: bool,
) {
    if glass {
        canvas.glass_box(frame, radius, (GLASS_READING_SHADE, 0.));
        canvas.glass_outline(frame, radius, rim.1);
        return;
    }
    canvas.gradient(frame, radius, rim);
    canvas.fill(
        [
            frame[0] + 1.0,
            frame[1] + 1.0,
            frame[2] - 2.0,
            frame[3] - 2.0,
        ],
        radius - 1.0,
        [27; 3],
    );
}

pub(crate) const CONFIRM_SIZE: (f64, f64) = (384., 154.);

pub(crate) fn paint_confirm_box(
    canvas: &mut Canvas<'_>,
    (cx, cy): (f64, f64),
    (pulse, button): (f64, crate::motion::ButtonTransform),
    (glass, morph): (bool, Option<crate::menu_motion::DialogFrame>),
) -> Rect {
    let rim = (
        tint([110, 48, 44], DELETE, 0.55 * pulse),
        tint([82, 38, 36], DELETE, 0.45 * pulse),
        tint([64, 34, 34], DELETE, 0.35 * pulse),
    );
    let (w, h) = CONFIRM_SIZE;
    let rect = [cx - w * 0.5, cy - h * 0.5, w, h];
    let area = morph.map_or_else(|| button.rect(rect), |frame| frame.rect);
    let radius = morph.map_or(button.radius(17.), |frame| frame.radius);
    paint_modal_box(canvas, (area, radius), rim, glass);
    rect
}

pub(crate) fn dialog_button_rects(center: f64, top: f64) -> [Rect; 2] {
    [center - 87., center + 87.].map(|x| [x - 81., top, 162., 32.])
}

pub(crate) fn paint_dialog_button(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (text, action, glass): (&str, Option<Color>, bool),
    pose: crate::tray::ControlPose,
) -> Result<()> {
    let pill = pose.transform.rect(area);
    let opacity = canvas.target.opacity;
    canvas.target.opacity *= 1.0 - 0.28 * pose.press;
    let radius = pill[3] * 0.5;
    let ink = if !glass {
        let base = action.unwrap_or([51; 3]);
        let fill = tint(base, WHITE, 20.0 / 255.0 * pose.hover);
        paint_glass_pill(canvas, pill, radius, fill);
        WHITE
    } else if let Some(accent) = action {
        use vnotch_core::imaging::palette::get_contrast_ratio;
        let (fill, ink, ..) = chip_palette(true, pose.hover, accent);
        canvas.fill(pill, radius, fill);
        if get_contrast_ratio(fill, WHITE) > get_contrast_ratio(fill, ink) {
            WHITE
        } else {
            ink
        }
    } else {
        let (fill, ink, ..) = inactive_palette(pose.hover, ACCENT, true);
        canvas.glass_control(pill, radius, (fill, [44; 3]));
        ink
    };
    let center = (area[0] + area[2] * 0.5, area[1] + area[3] * 0.5);
    let result = canvas.label(text, pose.transform.point(center), (12.5, ink));
    canvas.target.opacity = opacity;
    result
}

fn paint_glass_pill(canvas: &mut Canvas<'_>, area: Rect, radius: f64, fill: Color) {
    let [x, y, width, height] = area;
    let corner = radius.min(width * 0.5).min(height * 0.5);
    let top = tint(fill, WHITE, 12.0 / 255.0);
    let middle = tint(fill, WHITE, 4.0 / 255.0);
    let bottom = tint(fill, [0; 3], 8.0 / 255.0);
    let rim = (
        tint(top, WHITE, 40.0 / 255.0),
        tint(middle, WHITE, 12.0 / 255.0),
        tint(bottom, WHITE, 2.0 / 255.0),
    );
    canvas.gradient(area, corner, rim);
    if width > 2.0 && height > 2.0 {
        canvas.gradient(
            [x + 1.0, y + 1.0, width - 2.0, height - 2.0],
            (corner - 1.0).max(0.0),
            (top, middle, bottom),
        );
    }
}

fn paint_menu_shell_anchored(
    canvas: &mut Canvas<'_>,
    rect: Rect,
    scale: (f64, f64),
    anchor: (f64, f64),
) {
    let area = scaled_rect_anchored(rect, scale, anchor);
    let strain = (scale.0 - 1.0).hypot(scale.1 - 1.0);
    let radius = 12.0 * (1.0 + crate::motion::rubber_band(strain, 0.35));
    canvas.gradient(area, radius, ([76; 3], [46; 3], [36; 3]));
    if area[2] > 2.0 && area[3] > 2.0 {
        canvas.fill(
            [area[0] + 1.0, area[1] + 1.0, area[2] - 2.0, area[3] - 2.0],
            radius - 1.0,
            [28, 28, 32],
        );
    }
}

fn icon_bounds(
    target: &Target<'_>,
    center: (f64, f64),
    span: f64,
) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let scale = target.scale;
    let x0 =
        pixel_bound(((target.origin.0 + center.0 - span) * scale).floor()).max(target.clip.left);
    let x1 = pixel_bound(((target.origin.0 + center.0 + span) * scale).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 =
        pixel_bound(((target.origin.1 + center.1 - span) * scale).floor()).max(target.clip.top);
    let y1 = pixel_bound(((target.origin.1 + center.1 + span) * scale).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (x0..x1, y0..y1)
}

pub(crate) fn clip_subrect(target: &Target<'_>, area: Rect) -> super::clock::Clip {
    let (scale, origin, saved) = (target.scale, target.origin, target.clip);
    super::clock::Clip {
        left: saved
            .left
            .max(pixel_bound(((origin.0 + area[0]) * scale).floor())),
        right: saved
            .right
            .min(pixel_bound(((origin.0 + area[0] + area[2]) * scale).ceil())),
        top: saved
            .top
            .max(pixel_bound(((origin.1 + area[1]) * scale).floor())),
        bottom: saved
            .bottom
            .min(pixel_bound(((origin.1 + area[1] + area[3]) * scale).ceil())),
    }
}

fn paint_more_icon(
    target: &mut Target<'_>,
    center: (f64, f64),
    (zoom, angle): (f64, f64),
    ink: Color,
) {
    let scale = target.scale;
    let (sin, cos) = angle.sin_cos();
    let (col_range, row_range) = icon_bounds(target, center, 6.5 * zoom);
    let radius = 1.15 * zoom;
    for row in row_range {
        let ly = (f64::from(row) + 0.5) / scale - target.origin.1 - center.1;
        for col in col_range.clone() {
            let lx = (f64::from(col) + 0.5) / scale - target.origin.0 - center.0;
            let rx = lx * cos + ly * sin;
            let ry = ly * cos - lx * sin;
            let dist = (rx + 3.8 * zoom)
                .hypot(ry)
                .min(rx.hypot(ry))
                .min((rx - 3.8 * zoom).hypot(ry));
            let coverage = ((radius - dist) * scale + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                target.blend((col, row), ink, coverage);
            }
        }
    }
}

fn rounded_box_sdf(px: f64, py: f64, half: (f64, f64), radius: f64) -> f64 {
    let qx = px.abs() - (half.0 - radius);
    let qy = py.abs() - (half.1 - radius);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    outside + qx.max(qy).min(0.0) - radius
}

fn paint_copy_icon(target: &mut Target<'_>, center: (f64, f64), zoom: f64, ink: Color) {
    let scale = target.scale;
    let (cols, rows) = icon_bounds(target, center, 7.0 * zoom);
    let (half, radius, stroke) = ((3.1 * zoom, 3.6 * zoom), 1.2 * zoom, 0.55 * zoom);
    let shift = 1.45 * zoom;
    for row in rows {
        let ly = (f64::from(row) + 0.5) / scale - target.origin.1 - center.1;
        for col in cols.clone() {
            let lx = (f64::from(col) + 0.5) / scale - target.origin.0 - center.0;
            let front = rounded_box_sdf(lx - shift, ly - shift, half, radius);
            let back = rounded_box_sdf(lx + shift, ly + shift, half, radius);
            let dist = front.abs().min(back.abs().max(-(front - zoom)));
            let coverage = ((stroke - dist) * scale + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                target.blend((col, row), ink, coverage);
            }
        }
    }
}

fn paint_clear_icon(target: &mut Target<'_>, center: (f64, f64), zoom: f64, ink: Color) {
    let scale = target.scale;
    let (cols, rows) = icon_bounds(target, center, 6.0 * zoom);
    let (arm, radius) = (3.2 * zoom, 0.72 * zoom);
    for row in rows {
        let ly = (f64::from(row) + 0.5) / scale - target.origin.1 - center.1;
        for col in cols.clone() {
            let lx = (f64::from(col) + 0.5) / scale - target.origin.0 - center.0;
            let diag_down = f64::midpoint(lx, ly).clamp(-arm, arm);
            let diag_up = f64::midpoint(lx, -ly).clamp(-arm, arm);
            let dist = (lx - diag_down)
                .hypot(ly - diag_down)
                .min((lx - diag_up).hypot(ly + diag_up));
            let coverage = ((radius - dist) * scale + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                target.blend((col, row), ink, coverage);
            }
        }
    }
}

pub(crate) fn inactive_palette(
    hover: f64,
    accent: Color,
    glass: bool,
) -> (Color, Color, Color, Color) {
    let normal = chip_palette(false, hover, accent);
    if glass {
        let secondary = tint(crate::canvas::HISTORY_SECONDARY, WHITE, hover);
        (normal.0, WHITE, secondary, secondary)
    } else {
        normal
    }
}

pub(crate) fn chip_palette(
    selected: bool,
    hover: f64,
    accent: Color,
) -> (Color, Color, Color, Color) {
    if selected {
        (
            tint(accent, WHITE, 0.10 * hover),
            [34, 37, 43],
            [34, 37, 43],
            [41, 44, 50],
        )
    } else {
        (
            tint([18; 3], [38; 3], hover),
            tint([158; 3], WHITE, hover),
            tint([122; 3], WHITE, hover),
            tint([146; 3], [165; 3], hover),
        )
    }
}

struct CardFill<'a> {
    photo: Option<image::ImageBuffer<image::Rgba<u8>, &'a [u8]>>,
    solid: Option<Color>,
    direct: bool,
    photo_alpha: f64,
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Row-major alpha weights and blended channels stay in 0..=255"
)]
fn paint_edge_fade(target: &mut Target<'_>, area: Rect, strength: f64, left_to_right: bool) {
    if strength <= 0.001 || area[2] <= 0.5 || area[3] <= 0.5 || target.opacity <= 0.001 {
        return;
    }
    let s = target.scale;
    let x0 = pixel_bound(((target.origin.0 + area[0]) * s).floor()).max(target.clip.left);
    let x1 = pixel_bound(((target.origin.0 + area[0] + area[2]) * s).ceil())
        .min(target.clip.right.min(target.image.width()));
    let y0 = pixel_bound(((target.origin.1 + area[1]) * s).floor()).max(target.clip.top);
    let y1 = pixel_bound(((target.origin.1 + area[1] + area[3]) * s).ceil())
        .min(target.clip.bottom.min(target.image.height()));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let base = strength.clamp(0.0, 1.0) * 0.92 * target.opacity.clamp(0.0, 1.0);
    let alphas: Vec<u16> = (x0..x1)
        .map(|col| {
            let f = (((f64::from(col) + 0.5) / s - target.origin.0 - area[0]) / area[2])
                .clamp(0.0, 1.0);
            let w = if left_to_right { 1.0 - f } else { f };
            u16::from(byte(base * w * w * 255.0))
        })
        .collect();
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    for row in y0..y1 {
        let start = row as usize * stride + x0 as usize;
        for (dst, &a) in pixels[start..start + alphas.len()].iter_mut().zip(&alphas) {
            if a != 0 {
                let inv = 255 - a;
                for (ch, tint) in dst[..3].iter_mut().zip([10_u16, 10, 13]) {
                    *ch = ((u16::from(*ch) * inv + tint * a + 127) / 255) as u8;
                }
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Fixed-point bilinear weights stay in 0..=256 and output channels clamp to 0..=255"
)]
fn blend_scaled_row(
    (src_px, dst_px): (&[[u8; 4]], &mut [[u8; 4]]),
    (bw, top, bot): (u32, usize, usize),
    (wy, mul): (u32, u16),
    (center_x, inv_scale, cols): (f64, f64, std::ops::Range<u32>),
) {
    let (iwy, bw_usize) = (256 - wy, bw as usize);
    let (half_w, max_x) = (f64::from(bw) * 0.5 - 0.5, f64::from(bw - 1));
    for col in cols {
        let sx = (f64::from(col) + 0.5 - center_x) * inv_scale + half_w;
        if sx < -0.5 || sx > max_x + 0.5 {
            continue;
        }
        let cx = sx.clamp(0.0, max_x);
        let left_u = (cx.floor() as u32).min(bw - 1);
        let (left, right) = (left_u as usize, (left_u + 1).min(bw - 1) as usize);
        let wx = ((cx - f64::from(left_u)) * 256.0).round() as u32;
        let iwx = 256 - wx;
        let (c00, c10) = (
            src_px[top * bw_usize + left],
            src_px[top * bw_usize + right],
        );
        let (c01, c11) = (
            src_px[bot * bw_usize + left],
            src_px[bot * bw_usize + right],
        );
        let sample = |ch: usize| -> u16 {
            let tv = u32::from(c00[ch]) * iwx + u32::from(c10[ch]) * wx;
            let bv = u32::from(c01[ch]) * iwx + u32::from(c11[ch]) * wx;
            ((tv * iwy + bv * wy + 32_768) >> 16) as u16
        };
        let a = (sample(3) * mul + 127) / 255;
        if a != 0 {
            let inv = 255 - a;
            for (ch, slot) in dst_px[col as usize].iter_mut().enumerate() {
                let s = (sample(ch) * mul + 127) / 255;
                *slot = ((u16::from(*slot) * inv + 127) / 255 + s).min(255) as u8;
            }
        }
    }
}

fn scaled_surface_clip(
    target: &Target<'_>,
    center: (f64, f64),
    (bw, bh): (u32, u32),
    (sx, sy): (f64, f64),
) -> Option<[u32; 4]> {
    let half = (f64::from(bw) * 0.5 * sx, f64::from(bh) * 0.5 * sy);
    let x0 = pixel_bound((center.0 - half.0).floor()).max(target.clip.left);
    let x1 = pixel_bound((center.0 + half.0).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound((center.1 - half.1).floor()).max(target.clip.top);
    let y1 = pixel_bound((center.1 + half.1).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clipped row bounds and fixed-point interpolation weights stay nonnegative"
)]
fn blit_scaled_surface(
    target: &mut Target<'_>,
    buf: &RgbaImage,
    (x, y): (f64, f64),
    (card_scale, alpha_mul): (f64, f64),
) {
    let mul = u16::from(byte(
        alpha_mul.clamp(0.0, 1.0) * target.opacity.clamp(0.0, 1.0) * 255.0,
    ));
    let (bw, bh) = buf.dimensions();
    if mul == 0 || card_scale <= 0.05 || bw == 0 || bh == 0 {
        return;
    }
    let scale = target.scale;
    let center = (
        (target.origin.0 + x + 105.0) * scale,
        (target.origin.1 + y + 79.0) * scale,
    );
    let axes = crate::motion::liquid_axes(card_scale);
    let Some([x0, y0, x1, y1]) = scaled_surface_clip(target, center, (bw, bh), axes) else {
        return;
    };
    let (dst_stride, (src_px, _)) = (target.image.width() as usize, buf.as_raw().as_chunks::<4>());
    let (dst_px, _) = target.image.as_mut().as_chunks_mut::<4>();
    let max_y = f64::from(bh - 1);
    let (inv_x, inv_y) = (axes.0.recip(), axes.1.recip());
    for row in y0..y1 {
        let sy = (f64::from(row) + 0.5 - center.1) * inv_y + f64::from(bh) * 0.5 - 0.5;
        if !(-0.5..=max_y + 0.5).contains(&sy) {
            continue;
        }
        let cy = sy.clamp(0.0, max_y);
        let top_u = (cy.floor() as u32).min(bh - 1);
        let wy = ((cy - f64::from(top_u)) * 256.0).round() as u32;
        let start = row as usize * dst_stride;
        blend_scaled_row(
            (src_px, &mut dst_px[start..start + dst_stride]),
            (bw, top_u as usize, (top_u + 1).min(bh - 1) as usize),
            (wy, mul),
            (center.0, inv_x, x0..x1),
        );
    }
}

const CATEGORY_ICONS: [(&str, &str); 16] = [
    ("All", "clipboard.category.all"),
    ("Pin", "clipboard.category.pin"),
    ("Links", "clipboard.category.links"),
    ("Text", "clipboard.category.text"),
    ("Code", "clipboard.category.code"),
    ("Images", "clipboard.category.images"),
    ("Colors", "clipboard.category.colors"),
    ("Files", "clipboard.category.files"),
    ("Work", "clipboard.category.work"),
    ("Ideas", "clipboard.category.ideas"),
    ("Email", "clipboard.category.email"),
    ("Shopping", "clipboard.category.shopping"),
    ("Receipts", "clipboard.category.receipts"),
    ("Personal", "clipboard.category.personal"),
    ("Important", "clipboard.category.important"),
    ("Archive", "clipboard.category.archive"),
];

fn pill_overlap_ratio(pill_rect: Option<Rect>, x: f64, width: f64) -> f64 {
    let Some(pr) = pill_rect else {
        return 0.0;
    };
    let inner_l = x + 10.0;
    let inner_r = (x + width - 10.0).max(inner_l + 1.0);
    let overlap = (pr[0] + pr[2]).min(inner_r) - pr[0].max(inner_l);
    (overlap / (inner_r - inner_l)).clamp(0.0, 1.0)
}

type ChipLayout = (Vec<ChipGeom>, Option<(f64, f64)>, f64);

struct ChipGeom {
    name: String,
    icon: u32,
    title: String,
    number: String,
    draw_x: f64,
    width: f64,
    count_half: f64,
    pose: Option<CategoryInteractionPose>,
}

fn stamp_card_alpha(buf: &mut RgbaImage, scale: f64, frac: (f64, f64)) {
    let width = buf.width() as usize;
    let height = buf.height();
    let (pixels, _) = buf.as_mut().as_chunks_mut::<4>();
    for row in 0..height {
        let py = (f64::from(row) + 0.5 - frac.1) / scale;
        let dy = (py - 79.0).abs() - 67.0;
        let start = row as usize * width;
        for (col, pixel) in pixels[start..start + width].iter_mut().enumerate() {
            let col_u32 = u32::try_from(col).unwrap_or(u32::MAX);
            let px = (f64::from(col_u32) + 0.5 - frac.0) / scale;
            let dx = (px - 105.0).abs() - 93.0;
            let edge = 12.0
                - if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy)
                } else {
                    dx.max(dy)
                };
            pixel[3] = byte((edge * scale + 0.5).clamp(0.0, 1.0) * 255.0);
        }
    }
}

#[inline]
fn blend_premul_channel(dst: u8, src: u8, inv: u16) -> u8 {
    u8::try_from(((u16::from(dst) * inv + 127) / 255 + u16::from(src)).min(255)).unwrap_or(255)
}

fn blit_rect(
    target: &Target<'_>,
    (width, height): (u32, u32),
    origin: (i32, i32),
) -> Option<[usize; 6]> {
    let (card_width, card_height) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
    let left = i32::try_from(target.clip.left).ok()?;
    let right = i32::try_from(target.clip.right.min(target.image.width())).ok()?;
    let top = i32::try_from(target.clip.top).ok()?;
    let bottom = i32::try_from(target.clip.bottom.min(target.image.height())).ok()?;
    let col_start = origin.0.max(left);
    let col_end = (origin.0 + card_width).min(right);
    let row_start = origin.1.max(top);
    let row_end = (origin.1 + card_height).min(bottom);
    if col_start >= col_end || row_start >= row_end {
        return None;
    }
    Some([
        usize::try_from(col_start - origin.0).ok()?,
        usize::try_from(col_start).ok()?,
        usize::try_from(col_end - col_start).ok()?,
        usize::try_from(row_start - origin.1).ok()?,
        usize::try_from(row_start).ok()?,
        usize::try_from(row_end - row_start).ok()?,
    ])
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Blended premultiplied channels are clamped to 0..=255"
)]
fn blit_card_surface_alpha(
    target: &mut Target<'_>,
    buf: &RgbaImage,
    origin: (i32, i32),
    alpha_mul: f64,
) {
    let mul = u16::from(byte(
        alpha_mul.clamp(0.0, 1.0) * target.opacity.clamp(0.0, 1.0) * 255.0,
    ));
    if mul == 0 {
        return;
    }
    if mul == 255 {
        blit_card_surface(target, buf, origin);
        return;
    }
    let Some([src_x, dst_x, span, src_y, dst_y, rows]) =
        blit_rect(target, buf.dimensions(), origin)
    else {
        return;
    };
    let src_stride = buf.width() as usize;
    let dst_stride = target.image.width() as usize;
    let (card_pixels, _) = buf.as_raw().as_chunks::<4>();
    let (target_pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    for offset in 0..rows {
        let src_start = (src_y + offset) * src_stride + src_x;
        let dst_start = (dst_y + offset) * dst_stride + dst_x;
        let src_row = &card_pixels[src_start..src_start + span];
        let dst_row = &mut target_pixels[dst_start..dst_start + span];
        for (dst, src) in dst_row.iter_mut().zip(src_row) {
            let sa = (u16::from(src[3]) * mul + 127) / 255;
            if sa != 0 {
                let inv = 255 - sa;
                for ch in 0..4 {
                    let ps = (u16::from(src[ch]) * mul + 127) / 255;
                    dst[ch] = ((u16::from(dst[ch]) * inv + 127) / 255 + ps).min(255) as u8;
                }
            }
        }
    }
}

fn blit_card_surface(target: &mut Target<'_>, buf: &RgbaImage, origin: (i32, i32)) {
    let Some([src_x, dst_x, span, src_y, dst_y, rows]) =
        blit_rect(target, buf.dimensions(), origin)
    else {
        return;
    };
    let src_stride = buf.width() as usize;
    let dst_stride = target.image.width() as usize;
    let (card_pixels, _) = buf.as_raw().as_chunks::<4>();
    let (target_pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    for offset in 0..rows {
        let src_start = (src_y + offset) * src_stride + src_x;
        let dst_start = (dst_y + offset) * dst_stride + dst_x;
        let src_row = &card_pixels[src_start..src_start + span];
        let dst_row = &mut target_pixels[dst_start..dst_start + span];
        for (dst, src) in dst_row.iter_mut().zip(src_row) {
            let alpha = src[3];
            if alpha == 255 {
                *dst = *src;
            } else if alpha != 0 {
                let inv = u16::from(255 - alpha);
                dst[0] = blend_premul_channel(dst[0], src[0], inv);
                dst[1] = blend_premul_channel(dst[1], src[1], inv);
                dst[2] = blend_premul_channel(dst[2], src[2], inv);
                dst[3] = blend_premul_channel(dst[3], alpha, inv);
            }
        }
    }
}

fn bound_preview_words(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace().take(100) {
        if !out.is_empty() {
            out.push(' ');
        }
        for ch in word.chars().take(100) {
            out.push(ch);
        }
    }
    out
}

fn draw_wrapped_lines(
    canvas: &mut Canvas<'_>,
    lines: &[String],
    (x, y, width): (f64, f64, f64),
    (size, spacing): (f32, f64),
) -> Result<()> {
    for (row, line) in lines.iter().enumerate() {
        let row_y = y + spacing * layout_count(row);
        canvas.left(line, (x, row_y, width), (size, WHITE))?;
    }
    Ok(())
}

struct TrayLayers {
    search: (f64, f64),
    toolbar: (f64, f64),
    categories: (f64, f64),
    cards: (f64, f64),
    panels: (f64, f64),
}

impl TrayLayers {
    fn sample(tray: &Tray, frame: &Frame) -> Self {
        let elapsed = tray.fx.entrance_elapsed(frame.now - frame.tray_exit);
        let reduced = tray.reduced_motion();
        let layer = |delay, duration, drift, exit_delay| {
            let (opacity, dy) = match elapsed {
                None => (1.0, 0.0),
                Some(t) if reduced => (1.0 - (1.0 - progress(t, 80.0)).powi(3), 0.0),
                Some(t) => {
                    let remaining = (1.0 - progress(t - delay, duration)).powi(3);
                    (1.0 - remaining, drift * remaining)
                }
            };
            let fade = (1.0 - progress(frame.tray_exit - exit_delay, 180.0)).powi(3);
            (opacity * fade, dy * fade + 6.0 * (1.0 - fade))
        };
        Self {
            search: layer(0.0, 300.0, 6.0, 40.0),
            toolbar: layer(20.0, 300.0, 6.0, 40.0),
            categories: layer(40.0, 320.0, 8.0, 20.0),
            cards: layer(-1.0, 1.0, 0.0, 0.0),
            panels: layer(60.0, 360.0, 10.0, 0.0),
        }
    }
}

impl Panel<'_> {
    fn paint_page(&mut self, frame: &Frame, accent: &str) -> Result<f64> {
        let opacity = self.canvas.target.opacity;
        let layers = TrayLayers::sample(self.tray, frame);
        self.header(frame, &layers)?;
        self.canvas.target.opacity = opacity * layers.categories.0;
        let category_width = self.category_bar(54.0 + layers.categories.1)?;
        self.import_progress_bar();
        self.canvas.target.opacity = opacity * (1.0 - progress(frame.tray_exit, 180.0)).powi(5);
        self.drop_border();
        let empty =
            self.tray.data.page.cards.is_empty() && self.tray.fx.departing_cards().is_empty();
        let (fade, dy) = if empty { layers.panels } else { layers.cards };
        self.canvas.target.opacity = opacity * fade;
        self.cards(dy)?;
        self.canvas.target.opacity = opacity * layers.panels.0;
        self.overlay(accent)?;
        self.status()?;
        self.canvas.target.opacity = opacity;
        self.drop_feedback(frame);
        Ok(category_width)
    }

    fn import_progress_bar(&mut self) {
        let pose = self.chrome;
        let Some(ratio) = pose.import_progress else {
            return;
        };
        if pose.import_opacity <= 0.001 {
            return;
        }
        let span = (self.tray.width - 28.0).max(0.0);
        let y = 73.5 + pose.import_y;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pose.import_opacity * 0.16;
        self.canvas.fill([14.0, y, span, 2.5], 1.25, WHITE);
        self.canvas.target.opacity = saved * pose.import_opacity * 0.92;
        self.canvas
            .fill([14.0, y, (span * ratio).max(2.5), 2.5], 1.25, self.accent);
        self.canvas.target.opacity = saved;
    }

    fn drop_feedback(&mut self, frame: &Frame) {
        let pose = self.tray.drop_feedback_pose();
        if pose.glow <= 0.001 && pose.badge_opacity <= 0.001 {
            return;
        }
        let saved = self.canvas.target.opacity;
        if pose.glow > 0.001 {
            let rect = [
                2.0,
                2.0,
                (self.tray.width - 4.0).max(0.0),
                (frame.height - 4.0).max(0.0),
            ];
            self.canvas.target.opacity = saved * pose.glow * (12.0 / 255.0);
            self.canvas.fill(rect, frame.radius, WHITE);
            self.canvas.target.opacity = saved * pose.glow * (144.0 / 255.0);
            self.canvas.rounded_ring(rect, frame.radius, (1.5, WHITE));
        }
        if pose.badge_opacity > 0.001 {
            self.drop_badge(saved, pose.badge_opacity, pose.badge_scale);
        }
        self.canvas.target.opacity = saved;
    }

    fn drop_badge(&mut self, saved: f64, badge_opacity: f64, scale: f64) {
        let badge = scaled_rect([self.tray.width - 42.0, 12.0, 28.0, 28.0], scale);
        self.canvas.target.opacity = saved * badge_opacity * (238.0 / 255.0);
        self.canvas.fill(badge, badge[3] * 0.5, WHITE);
        let (cx, cy) = (self.tray.width - 28.0, 26.0);
        let pts = [
            [cx - 5.5 * scale, cy],
            [cx - 1.5 * scale, cy + 4.0 * scale],
            [cx + 5.5 * scale, cy - 4.0 * scale],
        ];
        self.canvas.target.opacity = saved * badge_opacity;
        self.canvas.stroke_polyline(&pts, 2.0 * scale, [21, 21, 25]);
    }

    fn status(&mut self) -> Result<()> {
        let Some((key, _)) = self.tray.dialogs.status else {
            return Ok(());
        };
        let pose = self.modal;
        if pose.status_opacity <= 0.001 {
            return Ok(());
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pose.status_opacity;
        let center = self.tray.width / 2.0;
        let message = self.assets.labels.get(key).map_or(key, String::as_str);
        let formatted;
        let message = if key == "clipboard.partialImport" {
            let (saved, failed) = self.tray.dialogs.partial_counts;
            formatted = message
                .replace("{0}", &saved.to_string())
                .replace("{1}", &saved.saturating_add(failed).to_string())
                .replace("{2}", &failed.to_string());
            formatted.as_str()
        } else {
            message
        };
        let width = (self.canvas.font.label(message, 12.0)?.advance / self.canvas.target.scale)
            .min(self.tray.width - 60.0);
        let y = 223.0 + pose.status_y;
        let pill = [center - width / 2.0 - 14.0, y, width + 28.0, 28.0];
        paint_glass_pill(&mut self.canvas, pill, 14.0, [45; 3]);
        self.canvas.left(
            message,
            (center - width / 2.0, y + 14.0, width + 0.01),
            (12.0, WHITE),
        )?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn symbol(&mut self, index: u32, at: (f64, f64), style: (f64, Color)) {
        self.canvas.icon(
            (self.assets.icons, index),
            at,
            (style.0 / 16.0, 0.0, style.1),
        );
    }

    fn header(&mut self, frame: &Frame, layers: &TrayLayers) -> Result<()> {
        let leaving = frame.page != vnotch_core::platform::NotchView::Secondary;
        let right = self.tray.width + if leaving { 32.0 } else { 0.0 };
        let available = (right - 332.0).clamp(36.0, 360.0);
        let x = (right - available) / 2.0 + 14.0;
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * layers.search.0;
        self.search(x, frame.nav_y + layers.search.1, available)?;
        self.canvas.target.opacity = opacity * layers.toolbar.0;
        let center = frame.nav_y + layers.toolbar.1 + 14.0;
        self.button(27, (right - 138.0, center), Hit::Add);
        self.button(28, (right - 106.0, center), Hit::SelectAll);
        let tail_hit = if self.tray.selection.is_empty() {
            Hit::Empty
        } else {
            Hit::Delete
        };
        self.button(24, (right - 74.0, center), tail_hit);
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn search(&mut self, x: f64, y: f64, available: f64) -> Result<()> {
        let center = y + 14.0;
        let glow = self.tray.motion.search_pose(self.tray.search);
        paint_search_field(
            &mut self.canvas,
            [x, y, available, 28.0],
            (self.accent, glow, self.liquid_glass),
        );
        self.hits.push(([x, y, available, 28.0], Hit::Search));
        self.symbol(
            16,
            (x + 20.75, center),
            (13.5 * (1.0 + 0.08 * glow), tint([190; 3], WHITE, glow)),
        );
        if available > 72.0 {
            self.search_content((x, y, available), center)?;
        }
        Ok(())
    }

    fn search_content(&mut self, (x, y, available): (f64, f64, f64), center: f64) -> Result<()> {
        let chrome = self.chrome;
        let rect = [x + 34.0, y, (available - 66.0).max(0.0), 28.0];
        *self.search_rect = rect;
        if self.tray.filter.query.is_empty() && self.tray.filter.field.preedit.is_empty() {
            self.paint_search_hint(rect, center, chrome.search_hint)?;
            if self.tray.search {
                self.draw_text_field(("", &self.tray.filter.field), rect, (12.5, true))?;
            }
        } else {
            let mask = self.draw_text_field(
                (&self.tray.filter.query, &self.tray.filter.field),
                rect,
                (12.5, self.tray.search),
            )?;
            *self.search_edge_mask = mask;
            self.paint_search_edge_fades(rect, y, chrome.search_fade);
        }
        if chrome.clear_opacity > 0.001 {
            self.clear_button(
                (x + available - 16.0, center + chrome.clear_y),
                [x + available - 32.0, y, 32.0, 28.0],
                chrome.clear_opacity,
            );
        }
        Ok(())
    }

    fn paint_search_hint(&mut self, rect: Rect, center: f64, fade: f64) -> Result<()> {
        if fade <= 0.001 {
            return Ok(());
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * fade;
        self.canvas.left(
            &self.assets.labels["clipboard.search"],
            (rect[0], center, rect[2]),
            (12.5, [200; 3]),
        )?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_search_edge_fades(&mut self, rect: Rect, y: f64, fade: (f64, f64)) {
        let span = 22.0_f64.min(rect[2] * 0.5);
        paint_edge_fade(
            &mut self.canvas.target,
            [rect[0], y + 2.0, span, 24.0],
            fade.0,
            true,
        );
        paint_edge_fade(
            &mut self.canvas.target,
            [rect[0] + rect[2] - span, y + 2.0, span, 24.0],
            fade.1,
            false,
        );
    }

    fn draw_text_field(
        &mut self,
        (text, field): (&str, &TextField),
        rect: Rect,
        (em, active): (f32, bool),
    ) -> Result<u8> {
        let caret = field.caret_pos(text);
        let display = if field.preedit.is_empty() {
            text.to_owned()
        } else {
            format!("{}{}{}", &text[..caret], field.preedit, &text[caret..])
        };
        let total_w = self.advance(&display, em)?;
        let caret_end = caret + field.preedit.len();
        let caret_w = self.advance(&display[..caret_end], em)?;
        let scroll = (caret_w - (rect[2] - 4.0))
            .max(0.0)
            .min((total_w - rect[2]).max(0.0));
        let saved_clip = self.canvas.target.clip;
        self.canvas.target.clip = clip_subrect(&self.canvas.target, rect);
        self.paint_text_selection((text, field), (rect, scroll), em)?;
        let center_y = rect[1] + rect[3] * 0.5;
        if !display.is_empty() {
            self.canvas.left(
                &display,
                (rect[0] - scroll, center_y, total_w + 4.0),
                (em, WHITE),
            )?;
        }
        self.paint_text_preedit_and_caret(
            (&display, caret, field.preedit.len()),
            (rect, scroll, caret_w),
            (em, active, field),
        )?;
        self.canvas.target.clip = saved_clip;
        let left_bit = u8::from(scroll > 1.0);
        let right_bit = u8::from(total_w - scroll > rect[2] + 1.0);
        Ok(left_bit | (right_bit << 1))
    }

    fn paint_text_selection(
        &mut self,
        (text, field): (&str, &TextField),
        (rect, scroll): (Rect, f64),
        em: f32,
    ) -> Result<()> {
        let sel = field.selection(text);
        if sel.is_empty() {
            return Ok(());
        }
        let sx = self.advance(&text[..sel.start], em)?;
        let ex = self.advance(&text[..sel.end], em)?;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * 0.32;
        self.canvas.fill(
            [
                rect[0] + sx - scroll,
                rect[1] + 5.0,
                (ex - sx).max(2.0),
                rect[3] - 10.0,
            ],
            3.0,
            self.accent,
        );
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_text_preedit_and_caret(
        &mut self,
        (display, caret, preedit_len): (&str, usize, usize),
        (rect, scroll, caret_w): (Rect, f64, f64),
        (em, active, field): (f32, bool, &TextField),
    ) -> Result<()> {
        if preedit_len > 0 {
            let start_w = self.advance(&display[..caret], em)?;
            let pre_w = (caret_w - start_w).max(2.0);
            self.canvas.fill(
                [
                    rect[0] + start_w - scroll,
                    rect[1] + rect[3] - 6.0,
                    pre_w,
                    1.5,
                ],
                0.5,
                self.accent,
            );
        }
        if active {
            let alpha = field.caret_alpha(self.tray.last_now, self.tray.reduced_motion());
            if alpha > 0.01 {
                let saved = self.canvas.target.opacity;
                self.canvas.target.opacity = saved * alpha;
                self.canvas.fill(
                    [
                        rect[0] + caret_w - scroll,
                        rect[1] + 6.0,
                        1.5,
                        rect[3] - 12.0,
                    ],
                    0.75,
                    WHITE,
                );
                self.canvas.target.opacity = saved;
            }
        }
        Ok(())
    }

    fn clear_button(&mut self, center: (f64, f64), hit_area: Rect, fade: f64) {
        let pose = self.tray.motion.control_pose(&Hit::Clear);
        let scale = pose.transform.scale;
        let center = pose.transform.point(center);
        let opacity = self.canvas.target.opacity;
        if pose.hover > 0.001 {
            let pill = scaled_rect([center.0 - 11.0, center.1 - 11.0, 22.0, 22.0], scale);
            self.canvas.target.opacity = opacity * fade * pose.hover;
            paint_glass_pill(&mut self.canvas, pill, pill[3] * 0.5, [34; 3]);
        }
        self.canvas.target.opacity = opacity * fade * (1.0 - 0.25 * pose.press);
        paint_clear_icon(
            &mut self.canvas.target,
            center,
            scale,
            tint(self.accent, WHITE, pose.hover),
        );
        self.canvas.target.opacity = opacity;
        if !self.tray.filter.query.is_empty() {
            self.hits.push((hit_area, Hit::Clear));
        }
    }

    fn button(&mut self, index: u32, (x, y): (f64, f64), hit: Hit) {
        let area = [x - 14.0, y - 14.0, 28.0, 28.0];
        let pose = self.tray.motion.control_pose(&hit);
        let scale = pose.transform.scale;
        let (x, y) = pose.transform.point((x, y));
        if self.liquid_glass {
            self.canvas
                .glass_box(pose.transform.rect(area), 14., (GLASS_READING_SHADE, 0.));
        }
        paint_toolbar_hover(&mut self.canvas, pose.transform.rect(area), pose.hover);
        let base = if index == 24 {
            DELETE
        } else if self.liquid_glass {
            crate::canvas::HISTORY_SECONDARY
        } else {
            [118; 3]
        };
        let bright = if index == 24 { [255, 105, 97] } else { WHITE };
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * (1.0 - 0.25 * pose.press);
        self.symbol(
            index,
            (x, y),
            (16.0 * scale, tint(base, bright, pose.hover)),
        );
        self.canvas.target.opacity = opacity;
        self.hits.push((area, hit));
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Bounds are intersected with the page clip"
    )]
    fn horizontal_clip(&mut self, inset: f64) {
        let t = &mut self.canvas.target;
        t.clip.left = t
            .clip
            .left
            .max(((t.origin.0 + inset) * t.scale).round() as u32);
        t.clip.right = t
            .clip
            .right
            .min(((t.origin.0 + self.tray.width - inset) * t.scale).round() as u32);
    }

    fn category_meta(
        &mut self,
        name: &str,
        icons: &[(&str, &str)],
    ) -> Result<(u32, String, String, (f64, f64))> {
        let matched = icons.iter().enumerate().find(|(_, (id, _))| *id == name);
        let index = matched.map_or(11, |(idx, _)| idx);
        let custom_key;
        let key = if let Some((_, (_, static_key))) = matched {
            *static_key
        } else {
            custom_key = format!("clipboard.category.{}", name.to_lowercase());
            custom_key.as_str()
        };
        let title = self
            .assets
            .labels
            .get(key)
            .or_else(|| {
                self.tray
                    .data
                    .labels
                    .iter()
                    .find(|l| l.id == name)
                    .map(|l| &l.name)
            })
            .map_or_else(|| name.to_owned(), Clone::clone);
        let number = self.tray.data.count_label(name);
        let icon = u32::try_from(index)?;
        let count_w = if name == "Personal" {
            10.0
        } else {
            self.advance(&number, 11.0)?
        };
        let width = 48.0 + self.advance(&title, 12.0)? + count_w;
        Ok((icon, title, number, (width, count_w * 0.5)))
    }

    fn hidden_reorder_id(&self) -> Option<&str> {
        self.tray
            .strip
            .reorder
            .active
            .as_ref()
            .map(|drag| drag.id.as_str())
            .or_else(|| {
                self.tray
                    .strip
                    .reorder
                    .landing
                    .as_ref()
                    .map(|l| l.id.as_str())
            })
    }

    fn category_bar(&mut self, y: f64) -> Result<f64> {
        let clip = self.canvas.target.clip;
        self.horizontal_clip(20.0);
        let hidden = self.hidden_reorder_id().map(str::to_owned);
        let elastic = self.tray.strip.scroll.elastic_x;
        let (mut items, active_slot, total_w) =
            self.collect_category_chips(&CATEGORY_ICONS, hidden.as_deref(), elastic)?;
        self.paint_category_surfaces(y, &mut items, hidden.as_deref());
        let pill = self.tray.strip.pill_pose();
        let pill_rect = if hidden.as_deref() == Some(self.tray.strip.category.as_str()) {
            None
        } else {
            self.paint_category_pill((y, elastic), pill, active_slot)
        };
        self.paint_category_foregrounds((y, pill.content_scale), items, pill_rect)?;
        if self.tray.strip.reorder.active.is_some() || self.tray.strip.reorder.landing.is_some() {
            self.category_reorder_overlay(y, &CATEGORY_ICONS)?;
        }
        self.paint_category_edge_fades(y);
        self.canvas.target.clip = clip;
        Ok(total_w)
    }

    fn collect_category_chips(
        &mut self,
        icons: &[(&str, &str)],
        hidden: Option<&str>,
        elastic: f64,
    ) -> Result<ChipLayout> {
        let order = self.tray.data.category_order();
        let start = 20.0 - self.tray.strip.scroll.offset + elastic;
        let mut x = start;
        let mut items = Vec::with_capacity(order.len());
        let mut active_slot = None;
        for name in order {
            let (icon, title, number, (width, count_half)) = self.category_meta(&name, icons)?;
            self.category_slots.push(CategorySlotGeom {
                id: name.clone(),
                x: x - 20.0 - elastic,
                width,
            });
            let draw_x = x + self.tray.strip.reorder.shift_for(&name);
            if name == self.tray.strip.category && hidden != Some(name.as_str()) {
                active_slot = Some((draw_x, width));
            }
            items.push(ChipGeom {
                name,
                icon,
                title,
                number,
                draw_x,
                width,
                count_half,
                pose: None,
            });
            x += width + 6.0;
        }
        Ok((items, active_slot, x - start))
    }

    fn paint_category_edge_fades(&mut self, y: f64) {
        let fade = self.chrome.cats_fade;
        paint_edge_fade(
            &mut self.canvas.target,
            [20.0, y - 14.0, 22.0, 28.0],
            fade.0,
            true,
        );
        paint_edge_fade(
            &mut self.canvas.target,
            [self.tray.width - 42.0, y - 14.0, 22.0, 28.0],
            fade.1,
            false,
        );
    }

    fn paint_category_surfaces(&mut self, y: f64, items: &mut [ChipGeom], hidden: Option<&str>) {
        for item in items {
            let left = item.draw_x.max(20.0);
            let right = (item.draw_x + item.width).min(self.tray.width - 20.0);
            if left < right && hidden != Some(item.name.as_str()) {
                let pose = self.tray.motion.category_pose(&item.name);
                item.pose = Some(pose);
                if item.name != self.tray.strip.category {
                    let (bg, ..) = chip_palette(false, pose.hover, self.accent);
                    let pill = scaled_rect(
                        [item.draw_x, y - 14.0, item.width, 28.0],
                        1.0 - 0.07 * pose.press,
                    );
                    let saved = self.canvas.target.opacity;
                    self.canvas.target.opacity = saved * (1.0 - 0.18 * pose.press) * pose.drop_dim;
                    self.chip_surface(pill, bg, pose.hover);
                    self.canvas.target.opacity = saved;
                }
            }
        }
    }

    fn paint_category_pill(
        &mut self,
        (y, elastic): (f64, f64),
        pill: CategoryPillPose,
        active_slot: Option<(f64, f64)>,
    ) -> Option<Rect> {
        let (raw_x, raw_w, sx, sy, pulse) = if pill.visible && !self.tray.strip.reorder.animating()
        {
            (
                20.0 + pill.x - self.tray.strip.scroll.offset + elastic,
                pill.width,
                pill.scale_x,
                pill.scale_y,
                pill.pulse_opacity,
            )
        } else if let Some((ax, aw)) = active_slot {
            (ax, aw, 1.0, 1.0, 0.0)
        } else {
            return None;
        };
        let pose = self.tray.motion.category_pose(&self.tray.strip.category);
        let press_s = 1.0 - 0.07 * pose.press;
        let span_w = raw_w * sx;
        let (press_x, press_y) = crate::motion::liquid_axes(press_s);
        let w = span_w * press_x;
        let h = 28.0 * sy * press_y;
        let rect = [raw_x + (span_w - w) * 0.5, y - h * 0.5, w, h];
        let (fill, ..) = chip_palette(true, pose.hover, self.accent);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * (1.0 - 0.18 * pose.press);
        self.canvas.fill(rect, (h * 0.5).min(13.0), fill);
        if pulse > 0.001 {
            self.canvas.target.opacity = saved * pulse * (34.0 / 255.0);
            self.canvas.fill(rect, (h * 0.5).min(13.0), WHITE);
        }
        self.canvas.target.opacity = saved;
        Some(rect)
    }

    fn paint_category_foregrounds(
        &mut self,
        (y, content_scale): (f64, f64),
        items: Vec<ChipGeom>,
        pill_rect: Option<Rect>,
    ) -> Result<()> {
        let moving = self.tray.strip.pill_active();
        for item in items {
            if let Some(pose) = item.pose {
                let left = item.draw_x.max(20.0);
                let right = (item.draw_x + item.width).min(self.tray.width - 20.0);
                let selected = item.name == self.tray.strip.category;
                let pop = if selected { content_scale } else { 1.0 };
                let cover = if moving {
                    pill_overlap_ratio(pill_rect, item.draw_x, item.width)
                } else {
                    f64::from(selected)
                };
                self.chip_foreground(
                    (item.draw_x, y, item.width),
                    (item.icon, &item.name, pop, cover),
                    (&item.title, &item.number, item.count_half, pose),
                )?;
                self.hits.push((
                    [left, y - 14.0, right - left, 28.0],
                    Hit::Category(item.name),
                ));
            }
        }
        Ok(())
    }

    fn category_reorder_overlay(&mut self, y: f64, icons: &[(&str, &str)]) -> Result<()> {
        if let Some(active) = &self.tray.strip.reorder.active {
            if active.valid {
                let marker = [
                    20.0 + self.tray.strip.reorder.gap_x.value,
                    y - 14.0,
                    active.width,
                    28.0,
                ];
                let saved = self.canvas.target.opacity;
                self.canvas.target.opacity = saved * 0.14;
                self.canvas.fill(marker, 13.0, [10, 132, 255]);
                self.canvas.target.opacity = saved * 0.72;
                self.canvas
                    .rounded_ring(marker, 13.0, (1.0, [10, 132, 255]));
                self.canvas.target.opacity = saved * 0.95;
                self.canvas
                    .fill([marker[0], y - 10.0, 2.0, 20.0], 1.0, [10, 132, 255]);
                self.canvas.target.opacity = saved;
            }
            let scale = self.tray.strip.reorder.ghost_scale_value();
            return self.paint_reorder_ghost(
                (&active.id, icons),
                (20.0 + active.ghost_x, y + active.ghost_y, active.width),
                (scale, active.ghost_opacity),
            );
        }
        if let Some(land) = &self.tray.strip.reorder.landing {
            return self.paint_reorder_ghost(
                (&land.id, icons),
                (20.0 + land.x, y, land.width),
                (land.scale, 1.0),
            );
        }
        Ok(())
    }

    fn paint_reorder_ghost(
        &mut self,
        (id, icons): (&str, &[(&str, &str)]),
        (x, y, width): (f64, f64, f64),
        (scale, ghost_opacity): (f64, f64),
    ) -> Result<()> {
        let (icon, title, number, (_, count_half)) = self.category_meta(id, icons)?;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * ghost_opacity;
        let pill = scaled_rect([x, y - 14.0, width, 28.0], scale);
        let (ink, sym, cnt) = if self.tray.strip.category == id {
            let (bg, ink, sym, cnt) = chip_palette(true, 1.0, self.accent);
            self.canvas.fill(pill, 13.0, bg);
            (ink, sym, cnt)
        } else {
            if self.liquid_glass {
                self.canvas.control_fill(pill, 13., ([41, 41, 45], true));
                self.canvas.glass_box(pill, 13., (0., 96. / 255.));
            } else {
                self.canvas
                    .fill(pill, 13.0, tint([41, 41, 45], WHITE, 96.0 / 255.0));
                self.canvas.fill(
                    [pill[0] + 1.0, pill[1] + 1.0, pill[2] - 2.0, pill[3] - 2.0],
                    12.0,
                    [41, 41, 45],
                );
            }
            (WHITE, WHITE, [190; 3])
        };
        self.symbol(icon, (x + 18.5, y), (13.0 * scale, sym));
        self.canvas
            .left(&title, (x + 31.0, y, width - 44.0), (12.0, ink))?;
        self.chip_tail((x, y, width), id, (&number, count_half, ink, cnt))?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn advance(&mut self, text: &str, em: f32) -> Result<f64> {
        Ok(self.canvas.font.label(text, em)?.advance / self.canvas.target.scale)
    }

    fn chip_foreground(
        &mut self,
        (x, y, width): (f64, f64, f64),
        (icon, id, content_scale, cover): (u32, &str, f64, f64),
        (title, count, count_half, pose): (&str, &str, f64, CategoryInteractionPose),
    ) -> Result<()> {
        let (ink, symbol, count_ink) = if cover <= 0.001 {
            let (_, ink, sym, cnt) = inactive_palette(pose.hover, self.accent, self.liquid_glass);
            (ink, sym, cnt)
        } else if cover >= 0.999 {
            let (_, ink, sym, cnt) = chip_palette(true, pose.hover, self.accent);
            (ink, sym, cnt)
        } else {
            let base = inactive_palette(pose.hover, self.accent, self.liquid_glass);
            let active = chip_palette(true, pose.hover, self.accent);
            (
                tint(base.1, active.1, cover),
                tint(base.2, active.2, cover),
                tint(base.3, active.3, cover),
            )
        };
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * (1.0 - 0.18 * pose.press) * pose.drop_dim;
        let icon_scale = 13.0 * content_scale * (1.0 + 0.03 * pose.hover - 0.07 * pose.press);
        self.symbol(icon, (x + 18.5, y), (icon_scale, symbol));
        self.canvas
            .left(title, (x + 31.0, y, width - 44.0), (12.0, ink))?;
        self.chip_tail((x, y, width), id, (count, count_half, ink, count_ink))?;
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn chip_surface(&mut self, pill: Rect, fill: Color, hover: f64) {
        if self.liquid_glass {
            self.canvas
                .glass_box(pill, 13., (GLASS_READING_SHADE, 24. / 255. * hover));
            return;
        }
        if hover > 0.001 {
            let rim = tint(fill, WHITE, 24.0 / 255.0 * hover);
            self.canvas.fill(pill, 13.0, rim);
            self.canvas.fill(
                [pill[0] + 1.0, pill[1] + 1.0, pill[2] - 2.0, pill[3] - 2.0],
                12.0,
                fill,
            );
        } else {
            self.canvas.fill(pill, 13.0, fill);
        }
    }

    fn chip_tail(
        &mut self,
        (x, y, width): (f64, f64, f64),
        id: &str,
        (count, half, ink, count_ink): (&str, f64, Color, Color),
    ) -> Result<()> {
        if id == "Personal" {
            self.symbol(
                if self.tray.data.unlocked { 18 } else { 17 },
                (x + width - 17.0, y),
                (10.0, ink),
            );
            return Ok(());
        }
        self.canvas
            .label(count, (x + width - 12.0 - half, y), (11.0, count_ink))
    }

    fn drop_border(&mut self) {
        let fade = self.chrome.drop_border;
        if fade <= 0.001 {
            return;
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * fade;
        paint_drop_border_cached(
            &mut self.canvas.target,
            self.tray.width,
            self.caches.drop_border,
        );
        self.canvas.target.opacity = saved;
    }

    fn empty(&mut self, dy: f64) -> Result<()> {
        let pose = self.modal;
        if self.tray.dialogs.lock_visible(&self.tray.overlay) || pose.empty_opacity <= 0.001 {
            return Ok(());
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pose.empty_opacity;
        let shift = dy + pose.empty_y;
        let center = self.tray.width / 2.0;
        if self.tray.filter.query.trim().is_empty() {
            self.symbol(29, (center, 141.84 + shift), (19.2, [238; 3]));
            let title = self.label_text("clipboard.empty");
            self.canvas
                .label(&title, (center, 174.0 + shift), (14.0, [242; 3]))?;
            std::mem::swap(self.canvas.font, self.medium);
            let hint = self.label_text("clipboard.dropHint");
            self.canvas
                .label(&hint, (center, 199.0 + shift), (12.0, [196; 3]))?;
            std::mem::swap(self.canvas.font, self.medium);
        } else {
            let message =
                self.assets.labels["clipboard.noResults"].replace("{0}", &self.tray.filter.query);
            let width = self.advance(&message, 14.0)?.min(380.0);
            let left = center - width * 0.5;
            self.canvas
                .left(&message, (left, 168.0 + shift, width + 0.01), (14.0, WHITE))?;
        }
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_departing_cards(&mut self, dy: f64) -> Result<()> {
        for ghost in self.tray.fx.departing_cards() {
            let gx = ghost.x - self.tray.cards.offset;
            if gx + 210.0 <= 14.0 || gx >= self.tray.width - 14.0 {
                continue;
            }
            let pos = (gx, 89.0 + dy + ghost.y);
            if let Some(key) = self.ensure_cached_card(&ghost.card, false)? {
                if let Some((_, cached)) = self.caches.card_cache.get(&key) {
                    blit_scaled_surface(
                        &mut self.canvas.target,
                        cached,
                        pos,
                        (ghost.scale, ghost.opacity),
                    );
                }
            } else {
                let buf =
                    self.render_card_offscreen(&ghost.card, CardPose::default(), (0.0, 0.0))?;
                blit_scaled_surface(
                    &mut self.canvas.target,
                    &buf,
                    pos,
                    (ghost.scale, ghost.opacity),
                );
            }
        }
        Ok(())
    }

    fn cards(&mut self, dy: f64) -> Result<()> {
        if self.tray.data.page.cards.is_empty() && self.tray.fx.departing_cards().is_empty() {
            return self.empty(dy);
        }
        let clip = self.canvas.target.clip;
        self.horizontal_clip(14.0);
        self.paint_departing_cards(dy)?;
        for (card, x) in self.viewport.visible_cards() {
            let anim = self.viewport.card_anim_pose(card.entry.id);
            let draw_x = x + anim.x_offset;
            let left = draw_x.max(14.0);
            let width = (draw_x + 210.0).min(self.tray.width - 14.0) - left;
            if width > 0.0 {
                self.hits
                    .push(([left, 89.0, width, 158.0], Hit::Card(card.entry.id)));
            }
            let pose = self.viewport.card_pose(card.entry.id);
            self.card_with_anim(card, (draw_x, 89.0 + dy + anim.y), (pose, anim))?;
        }
        self.paint_cards_chrome_overlays();
        self.canvas.target.clip = clip;
        Ok(())
    }

    fn paint_cards_chrome_overlays(&mut self) {
        if !self.liquid_glass {
            let fade = self.chrome.cards_fade;
            paint_edge_fade(
                &mut self.canvas.target,
                [14.0, 86.0, 26.0, 164.0],
                fade.0,
                true,
            );
            paint_edge_fade(
                &mut self.canvas.target,
                [self.tray.width - 40.0, 86.0, 26.0, 164.0],
                fade.1,
                false,
            );
        }
        if let Some(rect) = self.viewport.lasso_rect() {
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * (36.0 / 255.0);
            self.canvas.fill(rect, 4.0, [209, 213, 219]);
            self.canvas.target.opacity = saved * (192.0 / 255.0);
            self.canvas.rounded_ring(rect, 4.0, (1.0, [229, 231, 235]));
            self.canvas.target.opacity = saved;
        }
    }

    fn is_base_card_cacheable(&self, card: &ClipboardSearchCard) -> bool {
        let entry = &card.entry;
        !(entry.is_sensitive
            || entry.is_personal
            || self.tray.thumbs.fade(entry) < 0.999
            || self
                .tray
                .source_icon(entry)
                .is_some_and(|(_, fade)| fade < 0.999)
            || entry.kind == ClipboardKind::File
                && self
                    .tray
                    .file_icon(card)
                    .is_some_and(|(_, fade)| fade < 0.999))
    }

    fn build_card_key(&self, card: &ClipboardSearchCard, selected: bool) -> CardCacheKey {
        let entry = &card.entry;
        let photo_rev = self
            .tray
            .thumbnail(entry)
            .map_or(0, super::tray_image::Thumbnail::revision);
        let file_rev = if entry.kind == ClipboardKind::File {
            self.tray.file_icon_rev(card)
        } else {
            0
        };
        CardCacheKey {
            id: entry.id,
            content_hash: card_content_hash(card),
            scale_bits: self.canvas.target.scale.to_bits(),
            flags: u8::from(selected),
            photo_rev,
            source_rev: self.tray.source_icon_rev(entry),
            file_rev,
        }
    }

    fn ensure_cached_card(
        &mut self,
        card: &ClipboardSearchCard,
        selected: bool,
    ) -> Result<Option<CardCacheKey>> {
        if !self.is_base_card_cacheable(card) {
            return Ok(None);
        }
        let key = self.build_card_key(card, selected);
        if let Some((stamp, _)) = self.caches.card_cache.get_mut(&key) {
            *self.caches.cache_clock = self.caches.cache_clock.wrapping_add(1);
            *stamp = *self.caches.cache_clock;
            return Ok(Some(key));
        }
        let base_pose = CardPose {
            select: if selected { 1.0 } else { 0.0 },
            ..CardPose::default()
        };
        let rendered = self.render_card_base_offscreen(card, base_pose)?;
        lru_insert(
            self.caches.card_cache,
            (self.caches.cache_clock, 64),
            (key, rendered),
        );
        Ok(Some(key))
    }

    fn render_card_base_offscreen(
        &mut self,
        card: &ClipboardSearchCard,
        pose: CardPose,
    ) -> Result<RgbaImage> {
        let scale = self.canvas.target.scale;
        let card_w = pixel_bound((210.0 * scale).ceil());
        let card_h = pixel_bound((158.0 * scale).ceil());
        let mut buf = RgbaImage::new(card_w, card_h);
        let target = Target {
            clip: super::clock::Clip {
                left: 0,
                top: 0,
                right: card_w,
                bottom: card_h,
            },
            image: &mut buf,
            origin: (0.0, 0.0),
            scale,
            opacity: 1.0,
        };
        self.paint_offscreen_panel(target, card, (pose, true))?;
        stamp_card_alpha(&mut buf, scale, (0.0, 0.0));
        Ok(buf)
    }

    fn render_card_offscreen(
        &mut self,
        card: &ClipboardSearchCard,
        pose: CardPose,
        frac: (f64, f64),
    ) -> Result<RgbaImage> {
        let scale = self.canvas.target.scale;
        let card_w = pixel_bound((210.0 * scale + frac.0).ceil());
        let card_h = pixel_bound((158.0 * scale + frac.1).ceil());
        let mut buf = RgbaImage::new(card_w, card_h);
        let clip = super::clock::Clip {
            left: 0,
            top: 0,
            right: card_w,
            bottom: card_h,
        };
        let target = Target {
            clip,
            image: &mut buf,
            origin: (frac.0 / scale, frac.1 / scale),
            scale,
            opacity: 1.0,
        };
        self.paint_offscreen_panel(target, card, (pose, false))?;
        stamp_card_alpha(&mut buf, scale, frac);
        Ok(buf)
    }

    fn paint_offscreen_panel(
        &mut self,
        target: Target<'_>,
        card: &ClipboardSearchCard,
        (pose, base_only): (CardPose, bool),
    ) -> Result<()> {
        let (mut hits, mut slots) = (Vec::new(), Vec::new());
        let (mut search_r, mut modal_r, mut mask) = ([0.0; 4], [0.0; 4], 0u8);
        let mut sub = Panel {
            canvas: Canvas {
                target,
                font: self.canvas.font,
            },
            tray: self.tray,
            viewport: self.viewport,
            chrome: self.chrome,
            modal: self.modal,
            dialog_source: self.dialog_source,
            semibold: self.semibold,
            medium: self.medium,
            regular: self.regular,
            assets: self.assets,
            caches: self.caches.reborrow(),
            hits: &mut hits,
            category_slots: &mut slots,
            search_rect: &mut search_r,
            modal_field_rect: &mut modal_r,
            search_edge_mask: &mut mask,
            accent: self.accent,
            blur_effects: self.blur_effects,
            liquid_glass: self.liquid_glass,
        };
        if base_only {
            sub.paint_card_base(card, (0.0, 0.0), pose)
        } else {
            sub.paint_card_uncached(card, (0.0, 0.0), pose)
        }
    }

    fn paint_card_hover_overlay(
        &mut self,
        (x, y): (f64, f64),
        (pose, card_scale, alpha_mul): (CardPose, f64, f64),
    ) {
        if pose.hover <= 0.001 || alpha_mul <= 0.001 {
            return;
        }
        let rect = scaled_rect([x, y, 210.0, 158.0], card_scale);
        let radius = 12.0 * card_scale;
        let saved = self.canvas.target.opacity;
        let glaze = 12.0 * pose.hover * (1.0 - pose.select) / 255.0;
        if glaze > 0.001 {
            self.canvas.target.opacity = saved * alpha_mul * glaze;
            self.canvas.fill(rect, radius, WHITE);
        }
        self.canvas.target.opacity = saved * alpha_mul * (44.0 / 255.0) * pose.hover;
        self.canvas
            .rounded_ring(rect, radius, (1.2 * card_scale, WHITE));
        self.canvas.target.opacity = saved;
    }

    fn blit_cached_card(
        &mut self,
        key: CardCacheKey,
        (x, y): (f64, f64),
        (card_scale, anim_opacity): (f64, f64),
    ) {
        let Some((_, cached)) = self.caches.card_cache.get(&key) else {
            return;
        };
        if (card_scale - 1.0).abs() > 0.001 {
            blit_scaled_surface(
                &mut self.canvas.target,
                cached,
                (x, y),
                (card_scale, anim_opacity),
            );
            return;
        }
        let scale = self.canvas.target.scale;
        let origin = (
            vnotch_core::platform::round_to_i32_ties_even(
                (self.canvas.target.origin.0 + x) * scale,
            ),
            vnotch_core::platform::round_to_i32_ties_even(
                (self.canvas.target.origin.1 + y) * scale,
            ),
        );
        blit_card_surface_alpha(&mut self.canvas.target, cached, origin, anim_opacity);
    }

    fn paint_uncached_anim_card(
        &mut self,
        card: &ClipboardSearchCard,
        (x, y): (f64, f64),
        (pose, card_scale, opacity): (CardPose, f64, f64),
    ) -> Result<()> {
        let buf = self.render_card_offscreen(card, pose, (0.0, 0.0))?;
        if (card_scale - 1.0).abs() > 0.001 {
            blit_scaled_surface(&mut self.canvas.target, &buf, (x, y), (card_scale, opacity));
        } else {
            let scale = self.canvas.target.scale;
            let origin = (
                vnotch_core::platform::round_to_i32_ties_even(
                    (self.canvas.target.origin.0 + x) * scale,
                ),
                vnotch_core::platform::round_to_i32_ties_even(
                    (self.canvas.target.origin.1 + y) * scale,
                ),
            );
            blit_card_surface_alpha(&mut self.canvas.target, &buf, origin, opacity);
        }
        self.register_card_action_hits(&card.entry, (x, y), pose);
        Ok(())
    }

    fn card_with_anim(
        &mut self,
        card: &ClipboardSearchCard,
        (x, y): (f64, f64),
        (pose, anim): (CardPose, CardAnimPose),
    ) -> Result<()> {
        let card_scale = (1.0 - 0.05 * pose.press) * anim.scale;
        let select_settled = pose.select <= 0.001 || pose.select >= 0.999;
        let copied = self.viewport.copied_pose(card.entry.id, self.tray.last_now);
        if select_settled
            && copied.is_none()
            && let Some(key) = self.ensure_cached_card(card, pose.select >= 0.999)?
        {
            self.blit_cached_card(key, (x, y), (card_scale, anim.opacity));
            self.paint_card_hover_overlay((x, y), (pose, card_scale, anim.opacity));
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * anim.opacity;
            self.card_actions(&card.entry, (x, y), pose);
            self.canvas.target.opacity = saved;
            return Ok(());
        }
        if (card_scale - 1.0).abs() > 0.001 || anim.opacity < 0.999 {
            return self.paint_uncached_anim_card(card, (x, y), (pose, card_scale, anim.opacity));
        }
        self.paint_card_uncached(card, (x, y), pose)
    }

    fn paint_card_base(
        &mut self,
        card: &ClipboardSearchCard,
        (x, y): (f64, f64),
        pose: CardPose,
    ) -> Result<()> {
        let entry = &card.entry;
        self.card_surface(entry, (x, y), pose)?;
        let saved = self.canvas.target.opacity;
        self.paint_card_file(card, (x, y), saved)?;
        let preview = if entry.preview.is_empty() {
            &entry.title
        } else {
            &entry.preview
        };
        std::mem::swap(self.canvas.font, self.semibold);
        match entry.kind {
            _ if entry.is_sensitive => self.sensitive(entry, x, y)?,
            ClipboardKind::Image | ClipboardKind::File => {}
            ClipboardKind::Color => self.color_preview(preview, (x, y))?,
            _ => self.wrap_card_text(entry, preview, (x + 14.0, y + 25.0))?,
        }
        self.footer(card, x, y)?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn register_card_action_hits(
        &mut self,
        entry: &ClipboardEntry,
        (x, y): (f64, f64),
        pose: CardPose,
    ) {
        let menu_open = matches!(self.tray.overlay, Overlay::Menu(id, ..) if id == entry.id);
        let reveal = if menu_open || entry.is_pinned {
            1.0
        } else {
            pose.hover
        };
        if reveal <= 0.001 {
            return;
        }
        for (hit, cx) in [
            (Hit::CardCopy(entry.id), x + 147.0),
            (Hit::CardPin(entry.id), x + 169.0),
            (Hit::CardMenu(entry.id), x + 191.0),
        ] {
            let left = (cx - 10.0).max(14.0);
            let right = (cx + 10.0).min(self.tray.width - 14.0);
            if right > left {
                self.hits.push(([left, y + 9.0, right - left, 20.0], hit));
            }
        }
    }

    fn paint_card_uncached(
        &mut self,
        card: &ClipboardSearchCard,
        (x, y): (f64, f64),
        pose: CardPose,
    ) -> Result<()> {
        let entry = &card.entry;
        let copied = self.viewport.copied_pose(entry.id, self.tray.last_now);
        self.card_surface(entry, (x, y), pose)?;
        let saved = self.canvas.target.opacity;
        let content_op = copied.map_or(saved, |cp| saved * cp.content_opacity);
        self.canvas.target.opacity = content_op;
        self.paint_card_file(card, (x, y), content_op)?;
        let preview = if entry.preview.is_empty() {
            &entry.title
        } else {
            &entry.preview
        };
        std::mem::swap(self.canvas.font, self.semibold);
        match entry.kind {
            _ if entry.is_sensitive => self.sensitive(entry, x, y)?,
            ClipboardKind::Image | ClipboardKind::File => {}
            ClipboardKind::Color => self.color_preview(preview, (x, y))?,
            _ => self.wrap_card_text(entry, preview, (x + 14.0, y + 25.0))?,
        }
        self.footer(card, x, y)?;
        self.canvas.target.opacity = saved;
        self.card_actions(entry, (x, y), pose);
        if let Some(cp) = copied {
            self.paint_copied_overlay((x, y), cp)?;
        }
        Ok(())
    }

    fn paint_card_file(
        &mut self,
        card: &ClipboardSearchCard,
        (x, y): (f64, f64),
        base_opacity: f64,
    ) -> Result<()> {
        if card.entry.kind != ClipboardKind::File {
            return Ok(());
        }
        if !card.entry.is_sensitive {
            return self.file_card(card, x, y);
        }
        let reveal = self.viewport.mask_fade(card.entry.id);
        if reveal <= 0.001 {
            return Ok(());
        }
        self.canvas.target.opacity = base_opacity * reveal;
        let drawn = self.file_card(card, x, y);
        self.canvas.target.opacity = base_opacity;
        drawn?;
        let blur = 12.0 * (1.0 - reveal);
        if blur > 0.25 {
            let clip = clip_subrect(&self.canvas.target, [x + 4.0, y + 14.0, 202.0, 102.0]);
            blur_region_radius(
                self.canvas.target.image,
                clip,
                blur,
                self.canvas.target.scale,
            )?;
        }
        Ok(())
    }

    fn paint_copied_overlay(&mut self, (x, y): (f64, f64), pose: CopiedPose) -> Result<()> {
        let saved = self.canvas.target.opacity;
        if pose.scrim_opacity > 0.001 {
            self.canvas.target.opacity = saved * pose.scrim_opacity * (53.0 / 255.0);
            self.canvas.fill([x, y, 210.0, 158.0], 12.0, [0; 3]);
        }
        if pose.badge_opacity > 0.001 {
            self.paint_copied_badge((x + 105.0, y + 79.0), pose, saved)?;
        }
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_copied_badge(
        &mut self,
        (cx, cy): (f64, f64),
        pose: CopiedPose,
        saved: f64,
    ) -> Result<()> {
        let label = &self.assets.labels["clipboard.copied"];
        let text_w = self.advance(label, 12.0)?.min(130.0);
        let scale = pose.badge_scale;
        let width = text_w + 34.0;
        let pill = scaled_rect([cx - width * 0.5, cy - 14.0, width, 28.0], scale);
        self.canvas.target.opacity = saved * pose.badge_opacity;
        paint_glass_pill(&mut self.canvas, pill, pill[3] * 0.5, [28, 30, 34]);
        let check_x = cx - text_w * 0.5 - 8.0 * scale;
        let pts = [
            [check_x - 3.5 * scale, cy],
            [check_x - 0.8 * scale, cy + 2.8 * scale],
            [check_x + 4.0 * scale, cy - 3.0 * scale],
        ];
        self.canvas
            .stroke_polyline(&pts, 1.8 * scale, [98, 214, 134]);
        self.canvas.left(
            label,
            (cx - text_w * 0.5 + 4.0 * scale, cy, text_w + 1.0),
            (12.0, WHITE),
        )
    }

    fn color_preview(&mut self, preview: &str, (x, y): (f64, f64)) -> Result<()> {
        let width = self.advance(preview, 14.0)?.min(170.0);
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = 217.0 / 255.0;
        self.canvas
            .fill([x + 14.0, y + 13.0, width + 12.0, 25.0], 0.0, [0; 3]);
        self.canvas.target.opacity = opacity;
        self.canvas
            .left(preview, (x + 20.0, y + 25.5, 170.0), (14.0, WHITE))
    }

    fn card_actions(&mut self, entry: &ClipboardEntry, (x, y): (f64, f64), pose: CardPose) {
        let menu_open = matches!(self.tray.overlay, Overlay::Menu(id, ..) if id == entry.id);
        let reveal = if menu_open || entry.is_pinned {
            1.0
        } else {
            pose.hover
        };
        if reveal <= 0.001 {
            return;
        }
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * reveal;
        paint_glass_pill(
            &mut self.canvas,
            [x + 135.0, y + 7.0, 68.0, 24.0],
            7.0,
            [24; 3],
        );
        self.card_action_button(Hit::CardCopy(entry.id), (x + 147.0, y + 19.0), (0.0, false));
        self.card_action_button(
            Hit::CardPin(entry.id),
            (x + 169.0, y + 19.0),
            (0.0, entry.is_pinned),
        );
        self.card_action_button(
            Hit::CardMenu(entry.id),
            (x + 191.0, y + 19.0),
            (pose.menu_angle.to_radians(), false),
        );
        self.canvas.target.opacity = opacity;
    }

    fn card_action_button(&mut self, hit: Hit, (cx, cy): (f64, f64), (angle, pinned): (f64, bool)) {
        let pose = self.tray.motion.control_pose(&hit);
        let scale = pose.transform.scale;
        let opacity = self.canvas.target.opacity;
        if pose.hover > 0.001 {
            let glow = pose.transform.rect([cx - 9.0, cy - 9.0, 18.0, 18.0]);
            self.canvas.target.opacity = opacity * pose.hover;
            paint_glass_pill(&mut self.canvas, glow, glow[3] * 0.5, [48; 3]);
        }
        self.canvas.target.opacity = opacity * (1.0 - 0.25 * pose.press);
        self.card_action_glyph(
            &hit,
            pose.transform.point((cx, cy)),
            (scale, pose.hover, angle, pinned),
        );
        self.canvas.target.opacity = opacity;
        let left = (cx - 10.0).max(14.0);
        let right = (cx + 10.0).min(self.tray.width - 14.0);
        if right > left {
            self.hits.push(([left, cy - 10.0, right - left, 20.0], hit));
        }
    }

    fn card_action_glyph(
        &mut self,
        hit: &Hit,
        center: (f64, f64),
        (scale, hover, angle, pinned): (f64, f64, f64, bool),
    ) {
        let ink = tint([205; 3], WHITE, hover);
        match hit {
            Hit::CardCopy(_) => paint_copy_icon(&mut self.canvas.target, center, scale, ink),
            Hit::CardPin(_) => {
                let base = if pinned { [255, 214, 10] } else { [205; 3] };
                let bright = if pinned { [255, 224, 64] } else { WHITE };
                self.symbol(1, center, (13.0 * scale, tint(base, bright, hover)));
            }
            Hit::CardMenu(_) => {
                paint_more_icon(&mut self.canvas.target, center, (scale, angle), ink);
            }
            _ => {}
        }
    }

    fn sensitive(&mut self, entry: &ClipboardEntry, x: f64, y: f64) -> Result<()> {
        let Some(mask) = self.tray.masks.get(&entry.id) else {
            return Ok(());
        };
        let (left, top) = if entry.kind == ClipboardKind::Image {
            (x, y)
        } else {
            (x + 14.0, y + 13.0)
        };
        if !mask.revealed() {
            let start = left.max(14.0);
            let width = (left + mask.size.0).min(self.tray.width - 14.0) - start;
            if width > 0.0 {
                self.hits
                    .push(([start, top, width, mask.size.1], Hit::Reveal(entry.id)));
            }
        }
        if matches!(entry.kind, ClipboardKind::Image | ClipboardKind::File) {
            return mask.draw_dust_only(
                &mut self.canvas.target,
                (left, top),
                self.caches.dust_pixels,
            );
        }
        mask.draw(&mut self.canvas, (left, top), self.caches.dust_pixels)
    }

    fn card_surface(
        &mut self,
        entry: &ClipboardEntry,
        (x, y): (f64, f64),
        pose: CardPose,
    ) -> Result<()> {
        let reveal = if entry.is_sensitive {
            self.viewport.mask_fade(entry.id)
        } else {
            1.0
        };
        let thumb = (reveal > 0.001)
            .then(|| self.tray.thumbnail(entry))
            .flatten();
        let scale = self.canvas.target.scale;
        let mut scratch = prepare_sensitive_photo(entry, thumb, (reveal, scale))?;
        let raw = thumb.and_then(super::tray_image::Thumbnail::pixels);
        let (w, h) = (
            pixel_bound((210.0 * scale).ceil()),
            pixel_bound((158.0 * scale).ceil()),
        );
        let blurred = scratch.as_ref().and_then(|buf| {
            image::ImageBuffer::from_raw(buf.width(), buf.height(), buf.as_raw().as_slice())
        });
        let fill = CardFill {
            photo: blurred.or(raw),
            solid: card_color_swatch(entry),
            direct: scratch.is_none() && thumb.is_some_and(|item| item.is_fitted(scale, w, h)),
            photo_alpha: self.tray.thumbs.fade(entry) * reveal,
        };
        paint_media(&mut self.canvas.target, (x, y), &fill, card_style(pose));
        if let Some(buf) = &mut scratch {
            buf.as_mut().zeroize();
        }
        Ok(())
    }

    fn file_card(&mut self, card: &ClipboardSearchCard, x: f64, y: f64) -> Result<()> {
        let entry = &card.entry;
        let meta = &card.presentation;
        let tag = if entry.file_count > 1 {
            self.assets.labels["clipboard.fileCount"].replace("{0}", &entry.file_count.to_string())
        } else {
            meta.file_type_tag.clone()
        };
        let tag = self.canvas.trimmed(&tag, 127.0, 11.0)?;
        let badge_width = self.advance(&tag, 11.0)? + 12.0;
        let left = x + (210.0 - 31.0 - badge_width) * 0.5;
        self.paint_file_icon(card, (left, y + 30.0));
        let [alpha, red, green, blue] = meta.badge_argb.to_be_bytes();
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= f64::from(alpha) / 255.0;
        self.canvas.fill(
            [left + 31.0, y + 33.9367, badge_width, 16.1266],
            4.0,
            [red, green, blue],
        );
        self.canvas.target.opacity = opacity;
        self.canvas.label(
            &tag,
            (left + 31.0 + badge_width / 2.0, y + 42.0),
            (11.0, WHITE),
        )?;
        self.file_title(entry, x, y)
    }

    fn compute_file_title_lines(&mut self, title: &str) -> Result<Vec<String>> {
        let lines = self
            .regular
            .wrap_lines(title, 170.0 * self.canvas.target.scale, 11.0)?;
        let mut canvas = self.canvas.with_font(self.regular);
        let mut out = Vec::with_capacity(lines.len().min(2));
        for (i, line) in lines.iter().take(2).enumerate() {
            let text = if i == 1 && lines.len() > 2 {
                canvas.trimmed(&lines[1..].join(" "), 170.0, 11.0)?
            } else {
                canvas.trimmed(line, 170.0, 11.0)?
            };
            out.push(text);
        }
        Ok(out)
    }

    fn file_title(&mut self, entry: &ClipboardEntry, x: f64, y: f64) -> Result<()> {
        let draw = |panel: &mut Self, lines: &[String]| -> Result<()> {
            let mut canvas = panel.canvas.with_font(panel.regular);
            let mut cy = if lines.len() > 1 { y + 81.0 } else { y + 88.0 };
            for text in lines {
                canvas.label(text, (x + 105.0, cy), (11.0, WHITE))?;
                cy += 14.0;
            }
            Ok(())
        };
        if entry.is_personal {
            let lines = self.compute_file_title_lines(&entry.title)?;
            return draw(self, &lines);
        }
        let key = WrapCacheKey {
            id: entry.id,
            hash: fnv1a_64(entry.title.as_bytes()),
            width_px: pixel_bound((170.0 * self.canvas.target.scale).round()),
            size_bits: 11.0_f32.to_bits(),
        };
        if !self.caches.wrap_cache.contains_key(&key) {
            let computed = self.compute_file_title_lines(&entry.title)?;
            lru_insert(
                self.caches.wrap_cache,
                (self.caches.cache_clock, 256),
                (key, computed),
            );
        }
        if let Some((stamp, lines)) = self.caches.wrap_cache.get_mut(&key) {
            *self.caches.cache_clock = self.caches.cache_clock.wrapping_add(1);
            *stamp = *self.caches.cache_clock;
            let lines_copy = lines.clone();
            return draw(self, &lines_copy);
        }
        Ok(())
    }

    fn try_blit_app_icon(&mut self, index: i32, (x, y): (f64, f64), size: f64) -> bool {
        let strip = if (size - 20.0).abs() < 1e-6 {
            &self.assets.app_icons_20
        } else if (size - 24.0).abs() < 1e-6 {
            &self.assets.app_icons_24
        } else {
            return false;
        };
        let target = &mut self.canvas.target;
        let left = (x + target.origin.0) * target.scale;
        let top = (y + target.origin.1) * target.scale;
        let extent = size * target.scale;
        if left < 0.0
            || top < 0.0
            || left.fract().abs() >= 1e-4
            || top.fract().abs() >= 1e-4
            || (extent - f64::from(strip.side)).abs() >= 1e-4
        {
            return false;
        }
        let Ok(idx) = u32::try_from(index) else {
            return false;
        };
        if idx >= strip.count {
            return false;
        }
        strip.blit(
            target,
            idx,
            (pixel_bound(left.round()), pixel_bound(top.round())),
        );
        true
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Clipped icon bounds in physical pixels and normalized sampling coordinates"
    )]
    fn app_icon(&mut self, index: i32, (x, y): (f64, f64), size: f64) {
        if self.try_blit_app_icon(index, (x, y), size) {
            return;
        }
        let target = &mut self.canvas.target;
        let left = (x + target.origin.0) * target.scale;
        let top = (y + target.origin.1) * target.scale;
        let extent = size * target.scale;
        let atlas = self.assets.app_icons;
        let start = f64::from(index) * f64::from(atlas.height());
        for row in top as u32..(top + extent).ceil() as u32 {
            let v = (f64::from(row) + 0.5 - top) / extent;
            for col in left as u32..(left + extent).ceil() as u32 {
                let u = (f64::from(col) + 0.5 - left) / extent;
                let atlas_x = (start + u * f64::from(atlas.height())) / f64::from(atlas.width());
                if (0.0..=1.0).contains(&u)
                    && let Some(pixel) =
                        image::imageops::sample_bilinear(atlas, atlas_x as f32, v as f32)
                {
                    let [red, green, blue, alpha] = pixel.0;
                    target.blend((col, row), [red, green, blue], f64::from(alpha) / 255.0);
                }
            }
        }
    }

    fn paint_file_icon(&mut self, card: &ClipboardSearchCard, (x, y): (f64, f64)) {
        let ext = if card.presentation.file_extension.trim().is_empty() {
            card.entry.primary_extension.as_str()
        } else {
            card.presentation.file_extension.as_str()
        };
        if let Some(icon) = match_tray_icon_extension(ext) {
            self.app_icon(icon, (x, y), 24.0);
        } else if let Some((bitmap, fade)) = self.tray.file_icon(card) {
            crate::shell_icon_cache::draw_icon_rgba(
                &mut self.canvas.target,
                bitmap,
                [x, y, 24.0, 24.0],
                fade,
            );
        } else {
            self.app_icon(8, (x, y), 24.0);
        }
    }

    fn paint_source_icon(&mut self, entry: &ClipboardEntry, (x, y): (f64, f64)) {
        if let Some(icon) = resolve_entry_source_icon(entry) {
            self.app_icon(icon, (x, y), 20.0);
        } else if let Some((bitmap, fade)) = self.tray.source_icon(entry) {
            crate::shell_icon_cache::draw_icon_rgba(
                &mut self.canvas.target,
                bitmap,
                [x, y, 20.0, 20.0],
                fade,
            );
        } else {
            let icon = tray_icon_for_clipboard_kind(entry.kind as i32);
            self.app_icon(icon, (x, y), 20.0);
        }
    }

    fn footer(&mut self, card: &ClipboardSearchCard, x: f64, y: f64) -> Result<()> {
        let entry = &card.entry;
        self.paint_source_icon(entry, (x + 14.0, y + 127.0));
        let source = match resolve_entry_source_label(entry) {
            EntrySourceLabel::Personal => &self.assets.labels["clipboard.category.personal"],
            EntrySourceLabel::Screenshot => &self.assets.labels["clipboard.screenshot"],
            EntrySourceLabel::Clipboard => &self.assets.labels["clipboard.source"],
            EntrySourceLabel::App(app) => app,
        };
        let size = format_size(
            entry.byte_size,
            card.presentation.size_unit,
            &self.assets.labels["clipboard.bytes"],
            &self.assets.numbers.decimal,
        );
        let size_width =
            (self.medium.label(&size, 11.0)?.advance / self.canvas.target.scale).min(94.0);
        self.canvas.left(
            source,
            (x + 40.0, y + 137.0, 151.0 - size_width),
            (11.5, WHITE),
        )?;
        std::mem::swap(self.canvas.font, self.semibold);
        std::mem::swap(self.canvas.font, self.medium);
        self.canvas.left(
            &size,
            (x + 197.0 - size_width, y + 137.0, size_width + 0.01),
            (11.0, [165; 3]),
        )?;
        std::mem::swap(self.canvas.font, self.medium);
        Ok(())
    }

    fn compute_wrapped_lines(
        &mut self,
        text: &str,
        width: f64,
        (size, max_lines): (f32, usize),
    ) -> Result<Vec<String>> {
        let bounded = bound_preview_words(text);
        if bounded.is_empty() || max_lines == 0 {
            return Ok(Vec::new());
        }
        let wrapped =
            self.canvas
                .font
                .wrap_lines(&bounded, width * self.canvas.target.scale, size)?;
        let mut out = Vec::with_capacity(wrapped.len().min(max_lines));
        if wrapped.len() <= max_lines {
            for line in wrapped {
                out.push(self.canvas.trimmed(&line, width, size)?);
            }
        } else {
            for line in &wrapped[..max_lines - 1] {
                out.push(self.canvas.trimmed(line, width, size)?);
            }
            let tail = wrapped[max_lines - 1..].join(" ");
            out.push(self.canvas.trimmed(&tail, width, size)?);
        }
        Ok(out)
    }

    fn wrap_card_text(
        &mut self,
        entry: &ClipboardEntry,
        preview: &str,
        (x, y): (f64, f64),
    ) -> Result<()> {
        if entry.is_sensitive {
            return Ok(());
        }
        if entry.is_personal {
            return self.wrap(preview, (x, y, 182.0), (14.0, 19.0, 5));
        }
        let key = WrapCacheKey {
            id: entry.id,
            hash: fnv_bounded_bytes(preview.as_bytes()),
            width_px: pixel_bound((182.0 * self.canvas.target.scale).round()),
            size_bits: 14.0_f32.to_bits(),
        };
        if !self.caches.wrap_cache.contains_key(&key) {
            let computed = self.compute_wrapped_lines(preview, 182.0, (14.0, 5))?;
            lru_insert(
                self.caches.wrap_cache,
                (self.caches.cache_clock, 256),
                (key, computed),
            );
        }
        if let Some((stamp, lines)) = self.caches.wrap_cache.get_mut(&key) {
            *self.caches.cache_clock = self.caches.cache_clock.wrapping_add(1);
            *stamp = *self.caches.cache_clock;
            draw_wrapped_lines(&mut self.canvas, lines, (x, y, 182.0), (14.0, 19.0))?;
        }
        Ok(())
    }

    fn wrap(
        &mut self,
        text: &str,
        (x, y, width): (f64, f64, f64),
        (size, spacing, lines): (f32, f64, i32),
    ) -> Result<()> {
        let max_lines = usize::try_from(lines).unwrap_or(0);
        let computed = self.compute_wrapped_lines(text, width, (size, max_lines))?;
        draw_wrapped_lines(&mut self.canvas, &computed, (x, y, width), (size, spacing))
    }

    fn overlay(&mut self, theme: &str) -> Result<()> {
        match &self.tray.overlay {
            Overlay::None => self.paint_exiting_overlays(),
            Overlay::Menu(id, x, y) => self.menu(*id, (*x, *y)),
            Overlay::Private(_, first) => {
                self.lock_panel(first.is_some())?;
                if let Some((text, err)) = self.tray.dialogs.modal.reset_exiting() {
                    let cloned = text.to_owned();
                    self.paint_reset_card(&cloned, err, false)?;
                }
                Ok(())
            }
            Overlay::ResetPersonal(text) => self.reset_personal_dialog(&text.clone()),
            Overlay::Details(id) => self.details_sheet(*id),
            Overlay::Label(name) => self.label_dialog(&name.clone()),
            Overlay::Confirm(ids, all) => self.confirm_dialog(ids.len(), *all),
            Overlay::Approve(item) => {
                let message = approval_message(
                    &self.assets.labels["clipboard.largeFile"],
                    item,
                    &self.assets.numbers,
                );
                self.approval(&message, theme)
            }
        }
    }

    fn paint_exiting_overlays(&mut self) -> Result<()> {
        if self.tray.dialogs.lock_visible(&self.tray.overlay) {
            return self.lock_panel(self.tray.dialogs.lock_exiting_confirm());
        }
        if let Some(closing) = self.tray.motion.menu.closing_menu().cloned() {
            return self.paint_closing_menu(&closing);
        }
        if let Some((name, err)) = self.tray.dialogs.modal.label_exiting() {
            let cloned = name.to_owned();
            return self.paint_label_card(&cloned, err, false);
        }
        if let Some((count, all)) = self.tray.dialogs.modal.confirm_exiting() {
            return self.paint_confirm_card((count, all), false);
        }
        if let Some((text, err)) = self.tray.dialogs.modal.reset_exiting() {
            let cloned = text.to_owned();
            return self.paint_reset_card(&cloned, err, false);
        }
        if let Some(exiting) = self.tray.dialogs.modal.details_exiting() {
            let pose = self.modal;
            let (cloned, img) = (exiting.text.to_string(), exiting.image.clone());
            return self.paint_details_frame(
                (&cloned, img.as_deref()),
                None,
                (pose.details_opacity, pose.details_y),
            );
        }
        if self.tray.dialogs.modal.backdrop_dim_exiting() {
            return self.frost_backdrop(self.modal.dim);
        }
        Ok(())
    }

    fn lock_panel(&mut self, confirm_step: bool) -> Result<()> {
        let pose = self
            .tray
            .dialogs
            .lock_pose(&self.tray.overlay, self.tray.motion_mode);
        if pose.panel_opacity <= 0.001 && pose.exiting {
            return Ok(());
        }
        let width = (self.tray.width - 16.0).max(0.0);
        if !pose.exiting {
            self.hits.push(([8.0, 76.0, width, 184.0], Hit::Backdrop));
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pose.panel_opacity;
        let center = self.tray.width * 0.5;
        let dy = pose.panel_y;
        self.symbol(17, (center, 102.0 + dy), (18.0, WHITE));
        let title_key = if self.tray.data.configured {
            "clipboard.enterPin"
        } else if confirm_step {
            "clipboard.confirmStep"
        } else {
            "clipboard.setPin"
        };
        let title = self.label_text(title_key);
        self.canvas
            .label(&title, (center, 124.0 + dy), (13.0, WHITE))?;
        self.paint_lock_pin_pill(center + pose.shake_x, 154.0 + dy, pose);
        self.paint_lock_hint_and_links((center, 190.0 + dy), confirm_step, pose)?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_lock_pin_pill(&mut self, cx: f64, cy: f64, pose: LockPose) {
        let pill = [cx - 110.0, cy - 18.0, 220.0, 36.0];
        paint_glass_pill(&mut self.canvas, pill, 18.0, [32, 33, 38]);
        let dots_center = cx - 14.0;
        let saved = self.canvas.target.opacity;
        for (idx, dot) in pose.dots.iter().enumerate() {
            if dot.opacity <= 0.001 {
                continue;
            }
            let offset = (f64::from(u32::try_from(idx).unwrap_or(0)) - 2.5) * 19.0;
            let dot_rect = scaled_rect(
                [dots_center + offset - 5.0, cy - 5.0, 10.0, 10.0],
                dot.scale.max(0.1),
            );
            self.canvas.target.opacity = saved * dot.opacity;
            self.canvas
                .fill(dot_rect, dot_rect[2].min(dot_rect[3]) * 0.5, WHITE);
        }
        if pose.caret_opacity > 0.01 {
            let caret_x = dots_center + pose.caret_x;
            self.canvas.target.opacity = saved * pose.caret_opacity * 0.28;
            self.canvas
                .fill([caret_x - 3.0, cy - 12.0, 6.0, 24.0], 3.0, self.accent);
            self.canvas.target.opacity = saved * pose.caret_opacity;
            self.canvas
                .fill([caret_x - 1.0, cy - 11.0, 2.0, 22.0], 1.0, WHITE);
        }
        self.canvas.target.opacity = saved;
        self.paint_unlock_button((cx + 92.0, cy), pose.exiting);
    }

    fn paint_unlock_button(&mut self, (cx, cy): (f64, f64), exiting: bool) {
        let btn_pose = self.tray.motion.control_pose(&Hit::Accept);
        let scale = btn_pose.transform.scale;
        let area = [cx - 14.0, cy - 14.0, 28.0, 28.0];
        let pill = btn_pose.transform.rect(area);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * (1.0 - 0.22 * btn_pose.press);
        self.canvas.fill(
            pill,
            pill[3] * 0.5,
            tint(WHITE, self.accent, 0.12 * btn_pose.hover),
        );
        self.symbol(
            19,
            btn_pose.transform.point((cx, cy)),
            (12.0 * scale, [22, 22, 26]),
        );
        self.canvas.target.opacity = saved;
        if !exiting {
            self.hits.push((area, Hit::Accept));
        }
    }

    fn paint_lock_hint_and_links(
        &mut self,
        (center, y): (f64, f64),
        confirm_step: bool,
        pose: LockPose,
    ) -> Result<()> {
        if let Some((key, retry)) = self.tray.dialogs.lock_hint(self.tray.last_now) {
            let raw = self.label_text(key);
            let msg = retry.map_or(raw.clone(), |secs| raw.replace("{0}", &secs.to_string()));
            let is_err = key != "clipboard.confirmStep";
            let ink = if is_err { DELETE } else { [180; 3] };
            self.canvas.label(&msg, (center, y), (11.5, ink))?;
        }
        if confirm_step && !pose.exiting {
            let back = self.label_text("clipboard.pinBack");
            let w = self.advance(&back, 11.5)? + 20.0;
            let area = [center - w * 0.5, y + 14.0, w, 24.0];
            self.canvas
                .label(&back, (center, y + 26.0), (11.5, [205; 3]))?;
            self.hits.push((area, Hit::PinBack));
        } else if self.tray.data.configured && !pose.exiting {
            let forgot = self.label_text("clipboard.forgotPin");
            let w = self.advance(&forgot, 11.5)? + 20.0;
            let area = [center - w * 0.5, y + 14.0, w, 24.0];
            let ink = tint([142; 3], WHITE, pose.forgot_hover);
            self.canvas
                .label(&forgot, (center, y + 26.0), (11.5, ink))?;
            self.hits.push((area, Hit::ForgotPin));
        }
        Ok(())
    }

    fn dialog_frame(&self, target: Rect) -> Option<crate::menu_motion::DialogFrame> {
        if !self.liquid_glass || self.tray.motion_mode == crate::tray::MotionMode::Reduced {
            return None;
        }
        Some(
            self.tray
                .dialogs
                .modal
                .morph
                .frame(self.tray.last_now, self.dialog_source?, target),
        )
    }

    fn show_dialog_content(
        &mut self,
        morph: Option<crate::menu_motion::DialogFrame>,
        saved: f64,
    ) -> bool {
        let Some(frame) = morph else {
            return true;
        };
        self.canvas.target.opacity *= frame.content;
        if self.canvas.target.opacity <= 0.001 {
            self.canvas.target.opacity = saved;
            return false;
        }
        true
    }

    fn paint_modal_error(&mut self, err: Option<&str>, (x, y): (f64, f64)) -> Result<()> {
        if let Some(key) = err {
            let msg = self.label_text(key);
            self.canvas.left(&msg, (x, y, 336.0), (11.0, DELETE))?;
        }
        Ok(())
    }

    fn reset_personal_dialog(&mut self, text: &str) -> Result<()> {
        self.hits.clear();
        self.hits
            .push(([0.0, 0.0, self.tray.width, 268.0], Hit::Backdrop));
        self.paint_reset_card(text, self.tray.dialogs.modal.label_error(), true)
    }

    fn paint_reset_card(&mut self, text: &str, err: Option<&str>, interactive: bool) -> Result<()> {
        let pose = self.modal;
        let center = self.tray.width * 0.5 + pose.label_shake_x;
        let morph = self.dialog_frame([center - 192., 50., 384., 168.]);
        let opacity = morph.map_or(pose.reset_opacity, |frame| frame.opacity);
        if opacity <= 0.001 {
            return Ok(());
        }
        self.frost_backdrop(pose.reset_opacity)?;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * opacity;
        let (cx, cy) = morph.map_or((center, 134. + pose.reset_y), |frame| frame.center());
        let dy = cy - 134.;
        let left = cx - 168.0;
        let area = morph.map_or([cx - 192., 50. + dy, 384., 168.], |frame| frame.rect);
        paint_modal_box(
            &mut self.canvas,
            (area, morph.map_or(17., |frame| frame.radius)),
            ([110, 48, 44], [82, 38, 36], [64, 34, 34]),
            self.liquid_glass,
        );
        if !self.show_dialog_content(morph, saved) {
            return Ok(());
        }
        let title = self.label_text("clipboard.resetTitle");
        let desc = self.label_text("clipboard.resetConfirm");
        self.canvas
            .left(&title, (left, 72.0 + dy, 336.0), (13.5, WHITE))?;
        self.wrap(&desc, (left, 92.0 + dy, 336.0), (11.5, 15.0, 2))?;
        let box_rect = [left, 116.0 + dy, 336.0, 32.0];
        let hit = interactive.then_some(Hit::ResetField);
        self.paint_modal_input(box_rect, (text, "clipboard.typeDelete"), hit)?;
        self.paint_modal_error(err, (left, 156.0 + dy))?;
        self.dialog_buttons((cx, 166.0 + dy), "clipboard.reset", (true, interactive))?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn label_dialog(&mut self, name: &str) -> Result<()> {
        self.hits.clear();
        self.hits
            .push(([0.0, 0.0, self.tray.width, 268.0], Hit::Backdrop));
        self.paint_label_card(name, self.tray.dialogs.modal.label_error(), true)
    }

    fn paint_label_card(&mut self, name: &str, err: Option<&str>, interactive: bool) -> Result<()> {
        let pose = self.modal;
        self.frost_backdrop(pose.dim)?;
        let center = self.tray.width * 0.5 + pose.label_shake_x;
        let morph = self.dialog_frame([center - 192., 57., 384., 154.]);
        let opacity = morph.map_or(pose.label_opacity, |frame| frame.opacity);
        if opacity <= 0.001 {
            return Ok(());
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * opacity;
        let (cx, cy) = morph.map_or((center, 134. + pose.label_y), |frame| frame.center());
        let top = cy - 77.;
        let button = crate::motion::ButtonTransform::scaled(morph.map_or(pose.label_scale, |_| 1.));
        let frame = morph.map_or_else(|| button.rect([cx - 192., top, 384., 154.]), |f| f.rect);
        paint_modal_box(
            &mut self.canvas,
            (
                frame,
                morph.map_or(button.radius(17.), |frame| frame.radius),
            ),
            ([76; 3], [48; 3], [38; 3]),
            self.liquid_glass,
        );
        if !self.show_dialog_content(morph, saved) {
            return Ok(());
        }
        let title = self.label_text("clipboard.addLabel");
        self.canvas
            .left(&title, (cx - 168.0, top + 26.0, 336.0), (13.0, WHITE))?;
        let hit = interactive.then_some(Hit::LabelField);
        self.paint_modal_input(
            [cx - 168.0, top + 47.0, 336.0, 32.0],
            (name, "clipboard.labelHint"),
            hit,
        )?;
        self.paint_modal_error(err, (cx - 168.0, top + 89.0))?;
        self.dialog_buttons(
            (cx, top + 103.0),
            "clipboard.createLabel",
            (false, interactive),
        )?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_modal_input(
        &mut self,
        rect: Rect,
        (text, hint_key): (&str, &str),
        hit: Option<Hit>,
    ) -> Result<()> {
        if self.liquid_glass {
            paint_search_field(&mut self.canvas, rect, (self.accent, 0., true));
        } else {
            self.canvas.fill(rect, 8.0, [76; 3]);
            let fill_box = [rect[0] + 1.0, rect[1] + 1.0, rect[2] - 2.0, rect[3] - 2.0];
            self.canvas.fill(fill_box, 7.0, [42; 3]);
        }
        let inner = [rect[0] + 10.0, rect[1], rect[2] - 20.0, rect[3]];
        let show_hint =
            text.is_empty() && (hit.is_none() || self.tray.dialogs.modal_field.preedit.is_empty());
        if show_hint {
            let placeholder = self.label_text(hint_key);
            self.canvas.left(
                &placeholder,
                (inner[0], rect[1] + rect[3] * 0.5, inner[2]),
                (12.5, [150; 3]),
            )?;
        }
        if let Some(target_hit) = hit {
            *self.modal_field_rect = inner;
            self.draw_text_field((text, &self.tray.dialogs.modal_field), inner, (13.0, true))?;
            self.hits.push((rect, target_hit));
        } else if !text.is_empty() {
            self.canvas.left(
                text,
                (inner[0], rect[1] + rect[3] * 0.5, inner[2]),
                (13.0, WHITE),
            )?;
        }
        Ok(())
    }

    fn confirm_dialog(&mut self, count: usize, all: bool) -> Result<()> {
        self.hits.clear();
        self.hits
            .push(([0.0, 0.0, self.tray.width, 268.0], Hit::Backdrop));
        self.paint_confirm_card((count, all), true)
    }

    fn paint_confirm_card(&mut self, (count, all): (usize, bool), interactive: bool) -> Result<()> {
        let (center, pose) = (self.tray.width * 0.5, self.modal);
        self.frost_backdrop(pose.dim)?;
        let morph = self.dialog_frame([center - 192., 57., CONFIRM_SIZE.0, CONFIRM_SIZE.1]);
        let opacity = morph.map_or(pose.confirm_opacity, |frame| frame.opacity);
        if opacity <= 0.001 {
            return Ok(());
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * opacity;
        let (center, cy) = morph.map_or((center, 134. + pose.confirm_y), |frame| frame.center());
        let dy = cy - 134.;
        paint_confirm_box(
            &mut self.canvas,
            (center, cy),
            (pose.rim_pulse, Default::default()),
            (self.liquid_glass, morph),
        );
        if !self.show_dialog_content(morph, saved) {
            return Ok(());
        }
        let (key, accept) = if all {
            ("clipboard.emptyTrayConfirm", "clipboard.emptyTray")
        } else {
            ("clipboard.deleteConfirm", "clipboard.delete")
        };
        let message = self.label_text(key).replace("{0}", &count.to_string());
        self.wrap(
            &message,
            (center - 168.0, 84.0 + dy, 336.0),
            (13.0, 18.0, 4),
        )?;
        self.dialog_buttons((center, 160.0 + dy), accept, (true, interactive))?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn details_sheet(&mut self, id: EntryId) -> Result<()> {
        self.hits.clear();
        self.hits
            .push(([0.0, 0.0, self.tray.width, 268.0], Hit::Backdrop));
        let (text, img, sensitive) = if let Some((_, data)) = self.tray.dialogs.modal.details_data()
        {
            (
                data.text.to_string(),
                data.image.clone(),
                data.is_sensitive(),
            )
        } else {
            (String::new(), None, false)
        };
        let revealed = self
            .tray
            .masks
            .get(&id)
            .is_some_and(super::tray_dust::Mask::revealed);
        let display = if sensitive && !revealed {
            "••••••••••••".to_owned()
        } else {
            text
        };
        let pose = self.modal;
        self.paint_details_frame(
            (&display, img.as_deref()),
            Some((id, sensitive, revealed)),
            (pose.details_opacity, pose.details_y),
        )
    }

    fn paint_details_frame(
        &mut self,
        (text, img): (&str, Option<&RgbaImage>),
        active: Option<(EntryId, bool, bool)>,
        (opacity, dy): (f64, f64),
    ) -> Result<()> {
        if opacity <= 0.001 {
            return Ok(());
        }
        self.frost_backdrop(opacity)?;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * opacity;
        let w = (self.tray.width - 64.0).clamp(320.0, 540.0);
        let left = (self.tray.width - w) * 0.5;
        let box_rect = [left, 26.0 + dy, w, 216.0];
        self.canvas
            .gradient(box_rect, 15.0, ([76; 3], [48; 3], [38; 3]));
        self.canvas
            .fill([left + 1.0, 27.0 + dy, w - 2.0, 214.0], 14.0, [26, 26, 30]);
        let title = self.label_text("clipboard.details");
        self.canvas
            .left(&title, (left + 16.0, 44.0 + dy, w - 32.0), (13.0, WHITE))?;
        let body = [left + 16.0, 58.0 + dy, w - 32.0, 134.0];
        if let Some(photo) = img {
            self.paint_details_image(photo, body);
        } else {
            self.paint_details_text(text, body)?;
        }
        if let Some((_, sensitive, revealed)) = active {
            self.paint_details_actions((left, w), 202.0 + dy, (sensitive, revealed))?;
        }
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_details_image(&mut self, photo: &RgbaImage, body: Rect) {
        let pw = f64::from(photo.width().max(1));
        let ph = f64::from(photo.height().max(1));
        let fit = (body[2] / pw).min(body[3] / ph).min(1.0);
        let dw = pw * fit;
        let dh = ph * fit;
        let rect = [
            body[0] + (body[2] - dw) * 0.5,
            body[1] + (body[3] - dh) * 0.5,
            dw,
            dh,
        ];
        crate::shell_icon_cache::draw_icon_rgba(&mut self.canvas.target, photo, rect, 1.0);
    }

    fn paint_details_text(&mut self, text: &str, body: Rect) -> Result<()> {
        let saved_clip = self.canvas.target.clip;
        self.canvas.target.clip = clip_subrect(&self.canvas.target, body);
        let scroll = self.tray.dialogs.modal.details_scroll();
        let mut y = body[1] + 10.0 - scroll;
        for paragraph in text.lines().take(60) {
            let lines =
                self.regular
                    .wrap_lines(paragraph, body[2] * self.canvas.target.scale, 12.0)?;
            let mut canvas = self.canvas.with_font(self.regular);
            for line in lines {
                if y >= body[1] - 18.0 && y <= body[1] + body[3] + 18.0 {
                    canvas.left(&line, (body[0], y, body[2]), (12.0, [230; 3]))?;
                }
                y += 16.5;
            }
        }
        self.canvas.target.clip = saved_clip;
        Ok(())
    }

    fn paint_details_actions(
        &mut self,
        (left, w): (f64, f64),
        y: f64,
        (sensitive, revealed): (bool, bool),
    ) -> Result<()> {
        let close = self.label_text("clipboard.close");
        let copy = self.label_text("clipboard.copy");
        let mut right = left + w - 16.0;
        let close_w = self.advance(&close, 12.0)? + 26.0;
        right -= close_w;
        self.details_pill([right, y, close_w, 28.0], (&close, [50; 3]), Hit::Cancel)?;
        let copy_w = self.advance(&copy, 12.0)? + 26.0;
        right -= copy_w + 8.0;
        self.details_pill(
            [right, y, copy_w, 28.0],
            (&copy, [58, 62, 72]),
            Hit::DetailsCopy,
        )?;
        if sensitive {
            let key = if revealed {
                "clipboard.hidePassword"
            } else {
                "clipboard.revealPassword"
            };
            let label = self.label_text(key);
            let rw = self.advance(&label, 12.0)? + 26.0;
            right -= rw + 8.0;
            self.details_pill([right, y, rw, 28.0], (&label, [50; 3]), Hit::DetailsReveal)?;
        }
        Ok(())
    }

    fn details_pill(&mut self, area: Rect, (label, fill): (&str, Color), hit: Hit) -> Result<()> {
        let pose = self.tray.motion.control_pose(&hit);
        let pill = pose.transform.rect(area);
        let tone = tint(fill, WHITE, 0.12 * pose.hover);
        paint_glass_pill(&mut self.canvas, pill, pill[3] * 0.5, tone);
        let center = (area[0] + area[2] * 0.5, area[1] + area[3] * 0.5);
        self.canvas
            .label(label, pose.transform.point(center), (12.0, WHITE))?;
        self.hits.push((area, hit));
        Ok(())
    }

    fn label_text(&self, key: &str) -> String {
        self.assets
            .labels
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    fn frost_backdrop(&mut self, dim_amount: f64) -> Result<()> {
        let width = (self.tray.width - 16.0).max(0.0);
        if self.blur_effects {
            let cards_clip = clip_subrect(&self.canvas.target, [8.0, 76.0, width, 184.0]);
            blur_region(
                self.canvas.target.image,
                cards_clip,
                self.canvas.target.scale,
            )?;
        }
        let op = self.canvas.target.opacity.clamp(0.0, 1.0);
        let dim = 1.0 - 0.62 * dim_amount.clamp(0.0, 1.0) * op;
        let content_clip = clip_subrect(&self.canvas.target, [8.0, 0.0, width, 260.0]);
        dim_region(self.canvas.target.image, content_clip, dim);
        Ok(())
    }

    fn approval(&mut self, message: &str, accent: &str) -> Result<()> {
        let (width, pose) = (self.tray.width, self.modal);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pose.approve_opacity;
        let dy = pose.approve_y;
        self.hits.clear();
        self.canvas
            .fill([8.0, 76.0 + dy, width - 16.0, 184.0], 12.0, [53; 3]);
        self.canvas
            .fill([9.0, 77.0 + dy, width - 18.0, 182.0], 11.0, SURFACE);
        let limit = (width - 58.0).min(460.0);
        let mut lines = Vec::new();
        for paragraph in message.lines() {
            let max_px = limit * self.canvas.target.scale;
            lines.extend(self.canvas.font.wrap_lines(paragraph, max_px, 13.5)?);
        }
        let height = f64::from(u32::try_from(lines.len().min(6))?) * APPROVAL_LINE;
        let mut y = 168.0 + dy - (height + 16.0 + APPROVAL_BUTTON) / 2.0;
        for line in lines.iter().take(6) {
            let label = self.canvas.trimmed(line, limit, 13.5)?;
            let left = width * 0.5 - self.advance(&label, 13.5)? * 0.5;
            self.canvas.menu_text(
                &label,
                (left, y + APPROVAL_LINE * 0.5, limit),
                (13.5, WHITE),
            )?;
            y += APPROVAL_LINE;
        }
        self.approval_buttons(y, accent)?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn approval_buttons(&mut self, y: f64, accent: &str) -> Result<()> {
        let width = self.tray.width;
        let center = width / 2.0;
        let (base, strong) = resolve_accent(accent);
        let save = &self.assets.labels["clipboard.saveCopy"];
        let skip = &self.assets.labels["clipboard.skip"];
        let max = (width - 68.0) / 2.0;
        let left = (self.advance(save, 12.0)? + 26.0).min(max);
        let right = (self.advance(skip, 12.0)? + 26.0).min(max);
        let x = center - (left + right + 10.0) / 2.0;
        let surface = tint(SURFACE, WHITE, 24.0 / 255.0);
        self.approval_button(
            [x, y + 16.0, left, APPROVAL_BUTTON],
            Hit::Accept,
            (tint(surface, base, 30.0 / 255.0), strong),
        )?;
        self.approval_button(
            [x + left + 10.0, y + 16.0, right, APPROVAL_BUTTON],
            Hit::Cancel,
            (
                tint(surface, WHITE, 20.0 / 255.0),
                tint(SURFACE, WHITE, 208.0 / 255.0),
            ),
        )
    }

    fn approval_button(&mut self, area: Rect, hit: Hit, (fill, ink): (Color, Color)) -> Result<()> {
        let key = if hit == Hit::Accept {
            "clipboard.saveCopy"
        } else {
            "clipboard.skip"
        };
        let pose = self.tray.motion.control_pose(&hit);
        let fill = tint(fill, WHITE, 18.0 / 255.0 * pose.hover);
        let ink = tint(ink, WHITE, pose.hover);
        let pill = pose.transform.rect(area);
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * (1.0 - 0.28 * pose.press);
        paint_glass_pill(&mut self.canvas, pill, pill[3] * 0.5, fill);
        let label = self
            .canvas
            .trimmed(&self.assets.labels[key], area[2] - 24.0, 12.0)?;
        self.canvas.label(
            &label,
            pose.transform
                .point((area[0] + area[2] * 0.5, area[1] + area[3] * 0.5)),
            (12.0, ink),
        )?;
        self.canvas.target.opacity = opacity;
        self.hits.push((area, hit));
        Ok(())
    }

    fn dialog_buttons(
        &mut self,
        (center, top): (f64, f64),
        accept: &str,
        (danger, interactive): (bool, bool),
    ) -> Result<()> {
        let [cancel, confirm] = dialog_button_rects(center, top);
        for (area, key, hit) in [
            (cancel, "clipboard.cancel", Hit::Cancel),
            (confirm, accept, Hit::Accept),
        ] {
            let pose = self.tray.motion.control_pose(&hit);
            let text = self.label_text(key);
            let action = match hit {
                Hit::Accept if danger => Some(DELETE),
                Hit::Accept if self.liquid_glass => Some(self.accent),
                _ => None,
            };
            paint_dialog_button(
                &mut self.canvas,
                area,
                (&text, action, self.liquid_glass),
                pose,
            )?;
            if interactive {
                self.hits.push((area, hit));
            }
        }
        Ok(())
    }

    fn menu(&mut self, id: EntryId, (x, y): (f64, f64)) -> Result<()> {
        self.hits.clear();
        self.hits
            .push(([0.0, 0.0, self.tray.width, 268.0], Hit::Backdrop));
        let menu = self.viewport.card_menu(id);
        let Some(entry) = menu.entry.cloned() else {
            return Ok(());
        };
        let layout = menu.layout();
        let (left, top, height) = menu.bounds((x, y), &layout);
        let surface = self.tray.motion.menu.surface_pose();
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * surface.opacity;
        let (dx, dy) = (surface.x, surface.y);
        let clip = self.canvas.target.clip;
        self.menu_shell(
            [left + dx, top + dy, 200.0, height],
            (surface.scale_x, surface.scale_y),
            (surface.anchor, surface.opacity),
        )?;
        self.menu_highlight((left + dx, top + dy, height));
        self.paint_menu_rows((&entry, &layout), (left + dx, top, dy), true)?;
        self.canvas.target.clip = clip;
        self.paint_menu_submenu(&entry, (left, top))?;
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn paint_menu_submenu(
        &mut self,
        entry: &ClipboardEntry,
        (left, top): (f64, f64),
    ) -> Result<()> {
        if let Some(sub) = self.tray.motion.menu.submenu_pose() {
            self.paint_groups_submenu(entry, (left, top, sub), true)
        } else if let Some(sub) = self.tray.motion.menu.closing_submenu_pose() {
            self.paint_groups_submenu(entry, (left, top, sub), false)
        } else {
            Ok(())
        }
    }

    fn paint_closing_menu(&mut self, closing: &ClosingMenu) -> Result<()> {
        let menu = self.viewport.card_menu(closing.id);
        let Some(entry) = menu.entry.cloned() else {
            return Ok(());
        };
        let layout = menu.layout();
        let (left, top, height) = menu.bounds((closing.x, closing.y), &layout);
        let saved = self.canvas.target.opacity;
        let clip = self.canvas.target.clip;
        self.canvas.target.opacity = saved * closing.opacity;
        self.menu_shell(
            [
                left + closing.offset_x,
                top + closing.offset_y,
                200.0,
                height,
            ],
            (closing.scale_x, closing.scale_y),
            (closing.anchor, closing.opacity),
        )?;
        self.paint_menu_rows(
            (&entry, &layout),
            (left + closing.offset_x, top, closing.offset_y),
            false,
        )?;
        self.canvas.target.clip = clip;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn menu_shell(
        &mut self,
        rect: Rect,
        scale: (f64, f64),
        (anchor, progress): ((f64, f64), f64),
    ) -> Result<()> {
        if self.liquid_glass {
            let t = progress.clamp(0., 1.);
            let size = (
                crate::motion::mix(28. / rect[2], 1., t),
                crate::motion::mix(28. / rect[3], 1., t),
            );
            let area = scaled_rect_anchored(rect, size, anchor);
            crate::glass::inline_menu(&mut self.canvas.target, area, 12.)?;
            self.canvas.target.clip = clip_subrect(&self.canvas.target, area);
        } else {
            paint_menu_shell_anchored(&mut self.canvas, rect, scale, anchor);
        }
        Ok(())
    }

    fn menu_highlight(&mut self, (left, top, height): (f64, f64, f64)) {
        let Some(pill) = self.tray.motion.menu.pill() else {
            return;
        };
        let saved_clip = self.canvas.target.clip;
        self.canvas.target.clip = clip_subrect(
            &self.canvas.target,
            [left + 4.0, top + 4.0, 192.0, height - 8.0],
        );
        let press = crate::motion::ButtonTransform::scaled(1.0 - 0.02 * pill.press);
        let width = 190.0 * pill.width_scale;
        let fill = tint([218, 220, 227], [213, 139, 145], pill.danger);
        let alpha = (76.0 + 16.0 * pill.danger) / 255.0 * (1.0 - 0.25 * pill.press);
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * pill.opacity * alpha;
        let bounds = [
            left + 5.0 + (190.0 - width) * 0.5,
            top + 5.0 + pill.top,
            width,
            pill.height,
        ];
        self.canvas
            .fill(press.rect(bounds), press.radius(7.0), fill);
        self.canvas.target.opacity = opacity;
        self.canvas.target.clip = saved_clip;
    }

    fn paint_menu_rows(
        &mut self,
        (entry, layout): (&ClipboardEntry, &[(MenuRow, f64, f64)]),
        (left, top, drift_y): (f64, f64, f64),
        interactive: bool,
    ) -> Result<()> {
        let pill_active = self.tray.motion.menu.pill().is_some();
        for (row, offset, height) in layout {
            let row_y = top + 5.0 + offset;
            match row {
                MenuRow::Separator => {
                    let saved = self.canvas.target.opacity;
                    self.canvas.target.opacity = saved * (18.0 / 255.0);
                    self.canvas
                        .fill([left + 12.0, row_y + drift_y + 4.0, 176.0, 1.0], 0.0, WHITE);
                    self.canvas.target.opacity = saved;
                }
                MenuRow::Action(hit) => {
                    self.paint_menu_action_row(
                        (entry, hit),
                        ([left + 5.0, row_y, 190.0, *height], drift_y),
                        interactive && !pill_active,
                    )?;
                    if interactive {
                        self.hits
                            .push(([left + 5.0, row_y, 190.0, *height], hit.clone()));
                    }
                }
            }
        }
        Ok(())
    }

    fn paint_menu_action_row(
        &mut self,
        (entry, hit): (&ClipboardEntry, &Hit),
        (area, drift_y): (Rect, f64),
        fallback_hover: bool,
    ) -> Result<()> {
        let pose = self.tray.motion.control_pose(hit);
        let area = pose.transform.rect(area);
        let hovered = *hit == self.tray.motion.hover;
        if fallback_hover && hovered {
            let fill = if *hit == Hit::Delete {
                [96, 48, 52]
            } else {
                [66; 3]
            };
            self.canvas.control_fill(
                [area[0], area[1] + drift_y, area[2], area[3]],
                pose.transform.radius(7.0),
                (fill, self.liquid_glass),
            );
        }
        let ink = menu_row_ink(hit, hovered, pose.hover);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * (1.0 - 0.30 * pose.press);
        let cy = area[1] + drift_y + area[3] * 0.5;
        let icon = menu_row_icon(hit, entry, self.tray);
        self.symbol(icon, (area[0] + 15.0, cy), (14.0, ink));
        let label = self.menu_label(entry, hit);
        self.canvas
            .left(&label, (area[0] + 29.0, cy, 120.0), (12.5, ink))?;
        if let Some(hint) = menu_row_hint(hit) {
            let hw = self.advance(hint, 10.5)?;
            self.canvas.left(
                hint,
                (area[0] + area[2] - 10.0 - hw, cy, hw + 1.0),
                (10.5, [150; 3]),
            )?;
        }
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn paint_groups_submenu(
        &mut self,
        entry: &ClipboardEntry,
        (menu_left, menu_top, sub): (f64, f64, MenuSurfacePose),
        interactive: bool,
    ) -> Result<()> {
        let items = self.tray.data.menu_group_items(entry);
        if items.is_empty() || sub.opacity <= 0.001 {
            return Ok(());
        }
        let row_h = (232.0 / layout_count(items.len())).min(26.0);
        let (sub_w, sub_h) = (166.0, 10.0 + row_h * layout_count(items.len()));
        let sub_left = if menu_left + 204.0 + sub_w <= self.tray.width - 8.0 {
            menu_left + 204.0
        } else {
            (menu_left - sub_w - 4.0).max(8.0)
        };
        let (x, y) = (
            sub_left + sub.x,
            menu_top.clamp(6.0, (262.0 - sub_h).max(6.0)) + sub.y,
        );
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * sub.opacity;
        let clip = self.canvas.target.clip;
        self.menu_shell(
            [x, y, sub_w, sub_h],
            (sub.scale_x, sub.scale_y),
            (sub.anchor, sub.opacity),
        )?;
        let pill_active = interactive && self.submenu_highlight([x, y, sub_w, sub_h]);
        for (idx, (id, name, assigned)) in items.into_iter().enumerate() {
            let ry = y + 5.0 + row_h * layout_count(idx);
            let rect = [x + 5.0, ry, sub_w - 10.0, row_h];
            self.paint_submenu_row((&id, &name, assigned), rect, (interactive, !pill_active))?;
        }
        self.canvas.target.clip = clip;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn submenu_highlight(&mut self, [left, top, width, height]: Rect) -> bool {
        let Some(pill) = self.tray.motion.menu.submenu_pill() else {
            return false;
        };
        let saved_clip = self.canvas.target.clip;
        self.canvas.target.clip = clip_subrect(
            &self.canvas.target,
            [left + 4.0, top + 4.0, width - 8.0, height - 8.0],
        );
        let inner = width - 10.0;
        let press = crate::motion::ButtonTransform::scaled(1.0 - 0.02 * pill.press);
        let pw = inner * pill.width_scale;
        let alpha = (76.0 / 255.0) * (1.0 - 0.25 * pill.press);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * pill.opacity * alpha;
        let bounds = [
            left + 5.0 + (inner - pw) * 0.5,
            top + 5.0 + pill.top,
            pw,
            pill.height,
        ];
        self.canvas
            .fill(press.rect(bounds), press.radius(6.0), [218, 220, 227]);
        self.canvas.target.opacity = saved;
        self.canvas.target.clip = saved_clip;
        true
    }

    fn paint_submenu_row(
        &mut self,
        (id, name, assigned): (&str, &str, bool),
        area: Rect,
        (interactive, fallback_hover): (bool, bool),
    ) -> Result<()> {
        let hit = Hit::Assign(id.to_owned());
        let pose = self.tray.motion.control_pose(&hit);
        let hit_rect = area;
        let area = pose.transform.rect(area);
        if interactive && fallback_hover && hit == self.tray.motion.hover {
            self.canvas
                .neutral_fill(area, pose.transform.radius(6.0), (66, self.liquid_glass));
        }
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * (1.0 - 0.30 * pose.press);
        let display = self.group_display_name(id, name);
        let cy = area[1] + area[3] * 0.5;
        if assigned {
            let pts = [
                [area[0] + 7.0, cy],
                [area[0] + 10.0, cy + 3.0],
                [area[0] + 15.0, cy - 3.0],
            ];
            self.canvas.stroke_polyline(&pts, 1.5, self.accent);
        }
        self.canvas.left(
            &display,
            (area[0] + 21.0, cy, area[2] - 26.0),
            (12.0, WHITE),
        )?;
        self.canvas.target.opacity = saved;
        if interactive {
            self.hits.push((hit_rect, hit));
        }
        Ok(())
    }

    fn group_display_name(&self, id: &str, fallback: &str) -> String {
        let key = format!("clipboard.category.{}", id.to_lowercase());
        self.assets
            .labels
            .get(&key)
            .cloned()
            .unwrap_or_else(|| fallback.to_owned())
    }

    fn menu_label(&self, entry: &ClipboardEntry, hit: &Hit) -> String {
        let key = match hit {
            Hit::Copy => "clipboard.copy",
            Hit::Pin if entry.is_pinned => "clipboard.unpin",
            Hit::Pin => "clipboard.pin",
            Hit::Details => "clipboard.details",
            Hit::Groups => "clipboard.groups",
            Hit::MovePersonal if entry.is_personal => "clipboard.moveOut",
            Hit::MovePersonal => "clipboard.movePersonal",
            Hit::Archive if entry.is_archived => "clipboard.unarchive",
            Hit::Archive => "clipboard.archive",
            Hit::Delete => "clipboard.delete",
            Hit::Reveal(id)
                if self
                    .tray
                    .masks
                    .get(id)
                    .is_some_and(super::tray_dust::Mask::revealed) =>
            {
                "clipboard.hidePassword"
            }
            Hit::Reveal(_) => "clipboard.revealPassword",
            Hit::Assign(id) => return self.group_display_name(id, id),
            _ => return String::new(),
        };
        self.label_text(key)
    }
}

fn menu_row_icon(hit: &Hit, entry: &ClipboardEntry, tray: &Tray) -> u32 {
    match hit {
        Hit::Copy => 25,
        Hit::Pin => 1,
        Hit::Details => 23,
        Hit::Groups => 11,
        Hit::MovePersonal => 13,
        Hit::Archive => 15,
        Hit::Delete => 24,
        Hit::Reveal(id) => {
            if tray
                .masks
                .get(id)
                .is_some_and(super::tray_dust::Mask::revealed)
            {
                17
            } else {
                18
            }
        }
        _ if entry.is_personal => 13,
        _ => 11,
    }
}

fn menu_row_hint(hit: &Hit) -> Option<&'static str> {
    match hit {
        Hit::Copy => Some("Ctrl+C"),
        Hit::Delete => Some("Del"),
        Hit::Groups => Some("›"),
        _ => None,
    }
}

fn menu_row_ink(hit: &Hit, hovered: bool, hover_pose: f64) -> Color {
    let base = if *hit == Hit::Delete {
        DELETE
    } else {
        [220; 3]
    };
    let bright = if *hit == Hit::Delete {
        [255, 105, 97]
    } else {
        WHITE
    };
    let active = if hovered {
        hover_pose.max(0.5)
    } else {
        hover_pose
    };
    tint(base, bright, active)
}
