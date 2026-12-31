use super::atlas::Tile;
use super::backdrop::BackdropPainter;
use super::backdrop::{BackdropLayers, WidgetBackground};
use super::chrome::ChromePainter;
use super::content_shadow::ContentShadow;
use super::cover::CoverPainter;
use super::fonts::media_title_top;
use super::layers::{composite, glass_ink};
use super::redraw::StaticScene;
use super::sampling::{ArtworkRow, ArtworkSample};
use super::shadow::{ShadowRow, band_alpha, distance, ear_width, hover_glow, shadow_alpha};
use super::shell::ShellPainter;
use super::tiles::TilePainter;
use super::transport::glass_progress;
use super::viewport::BackdropMask;
use super::{Renderer, WIDTH, main_atlas, network_header_icons};
use crate::clock::Clip;
use crate::media::MediaPalette;
use crate::motion::MainView;
use image::{Rgba, RgbaImage};
use vnotch_core::platform::NotchView;
use vnotch_core::power::TICKS_PER_SECOND;
use windows_sys::Win32::Foundation::SYSTEMTIME;

#[test]
fn artwork_scanlines_match_image_sampling_at_edges_and_fractional_scales() {
    for (w, h) in [(0, 0), (1, 1), (1, 17), (21, 1), (73, 64), (128, 192)] {
        let image = RgbaImage::from_fn(w, h, |x, y| {
            Rgba((x * 173 + y * 367).wrapping_mul(0x753a_98e7).to_le_bytes())
        });
        for j in -1_i16..=80 {
            let v = f32::from(j) / 79.0;
            let row = ArtworkRow::new(&image, f64::from(v));
            for i in -1_i16..=152 {
                let u = f32::from(i) / 151.0;
                let x = ArtworkSample::new(f64::from(u), w);
                let actual = row.as_ref().zip(x).map(|(line, col)| line.sample(col));
                assert_eq!(actual, image::imageops::sample_bilinear(&image, u, v));
            }
        }
    }
}

#[test]
fn clock_drag_invalidates_static_scene_until_settled() -> crate::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.);
    let time = SYSTEMTIME::default();
    let cached =
        |view: &mut MainView, now| StaticScene::new(&view.frame(now), &time, view).is_some();
    assert!(cached(&mut view, 1000.));
    view.widget_motion.drag(10.);
    assert!(!cached(&mut view, 1010.));
    view.widget_motion.snap(1020.);
    assert!(!cached(&mut view, 1100.));
    assert!(cached(&mut view, 1210.));
    Ok(())
}

#[test]
fn lyrics_and_canvas_use_distinct_masks_and_preserve_shell_alpha() -> crate::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.);
    let frame = view.frame(1100.);
    let image = RgbaImage::from_pixel(40, 78, Rgba([255, 255, 255, 255]));
    for dpi in [96, 120, 144] {
        let mut renderer = Renderer::new(dpi, false)?;
        let clip = super::viewport::Viewport::from_renderer(&renderer).media_clip(&frame, 0.);
        let mut sample = |style| {
            renderer.surface.fill(0);
            BackdropPainter::bind(&mut renderer).widget_background(
                &frame,
                (0., clip, frame.expanded_width()),
                (&image, 1., style),
            );
            assert!(renderer.surface.pixels().all(|p| p[3] == 0));
            renderer.surface.pixels().map(|p| p[0]).max().unwrap()
        };
        assert!((184..=187).contains(&sample(WidgetBackground::Lyrics)));
        assert!((235..=238).contains(&sample(WidgetBackground::Canvas(1.))));
        assert!((46..=48).contains(&sample(WidgetBackground::Canvas(0.2))));
    }
    Ok(())
}

#[test]
fn clipping_media_masks_preserves_the_final_shell() -> crate::Result<()> {
    let texture = RgbaImage::from_fn(73, 41, |x, y| {
        Rgba([x.to_le_bytes()[0], y.to_le_bytes()[0], 223, 255])
    });
    let mask = BackdropMask {
        rect: [293.5, 72.0, 350.0, 200.0],
        center: (0.30, 0.56),
        radius: 0.52,
        stops: [255.0, 153.0, 68.0],
    };
    for (dpi, island) in [(96, false), (120, true), (144, false)] {
        let mut renderer = Renderer::new(dpi, island)?;
        let mut view = MainView::new(crate::Layout {
            island,
            widget: true,
        })?;
        view.toggle(0.0);
        let top = if island { 8.0 } else { 0.0 };
        for elapsed in [38.5, 152.2, 575.0] {
            let frame = view.frame(elapsed);
            let mut layers = BackdropLayers {
                current: (&texture, 0.79, 1.0),
                outgoing: Some((&texture, 0.31, 1.0)),
                fade: 0.6,
                alpha: frame.content_alpha,
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: renderer.surface.width(),
                    bottom: renderer.surface.height(),
                },
            };
            renderer.surface.fill(0);
            BackdropPainter::bind(&mut renderer).backdrop_mask(&mask, &layers);
            ShellPainter::bind(&mut renderer).shell(&frame, top);
            let reference = renderer.surface.clone();
            layers.clip =
                super::viewport::Viewport::from_renderer(&renderer).media_clip(&frame, top);
            renderer.surface.fill(0);
            BackdropPainter::bind(&mut renderer).backdrop_mask(&mask, &layers);
            ShellPainter::bind(&mut renderer).shell(&frame, top);
            assert!(
                renderer.surface == reference,
                "dpi={dpi}, elapsed={elapsed}"
            );
        }
    }
    Ok(())
}

#[test]
fn media_title_aligns_the_atlas_baseline_to_the_device_grid() {
    for (top, scale, baseline) in [
        (28.735, 1.0, 42.0),
        (29.235, 1.0, 43.0),
        (44.735, 1.25, 73.0),
        (44.735, 1.5, 87.0),
    ] {
        let placed = media_title_top(top, scale);
        assert!(((placed + 13.25) * scale - baseline).abs() < 1e-9);
    }
}

#[test]
fn group_shadow_casts_below_opaque_ink_without_darkening_it() -> super::super::Result<()> {
    let mut layer = RgbaImage::new(40, 40);
    for row in 16..24 {
        for col in 16..24 {
            layer.put_pixel(col, row, Rgba([255; 4]));
        }
    }
    let clip = Clip {
        left: 0,
        top: 0,
        right: 40,
        bottom: 40,
    };
    let mut shadow = ContentShadow::default();
    shadow.capture(&layer, clip, 1.0)?;
    let mut backdrop = RgbaImage::from_pixel(40, 40, Rgba([120, 150, 210, 255]));
    shadow.compose(&mut backdrop, clip, (1.0, 1.0));
    assert_eq!(backdrop.get_pixel(19, 19).0, [255; 4]);
    assert_eq!(backdrop.get_pixel(0, 0).0, [120, 150, 210, 255]);
    assert!(backdrop.get_pixel(19, 24)[0] < backdrop.get_pixel(19, 15)[0]);
    assert_eq!(backdrop.get_pixel(19, 24)[3], 255);
    Ok(())
}

#[test]
fn shadow_reuses_coverage_across_background_and_color_changes() -> super::super::Result<()> {
    let mut layer = RgbaImage::new(54, 35);
    let clip = Clip {
        left: 5,
        top: 2,
        right: 45,
        bottom: 32,
    };
    let mut shadow = ContentShadow::default();
    for x in 16..26 {
        for y in 11..21 {
            layer.put_pixel(x, y, Rgba([160, 0, 0, 0]));
        }
    }
    shadow.capture(&layer, clip, 1.0)?;
    let mask = shadow.blurred.clone();
    assert!(mask.iter().any(|&v| v > 0));
    shadow.scratch.clear();
    layer.put_pixel(0, 0, Rgba([255; 4]));
    layer.put_pixel(20, 16, Rgba([0, 160, 0, 160]));
    shadow.capture(&layer, clip, 1.0)?;
    assert!(shadow.scratch.is_empty());
    assert_eq!(shadow.blurred, mask);
    let mut backdrop = RgbaImage::from_pixel(54, 35, Rgba([30, 60, 90, 255]));
    shadow.compose(&mut backdrop, clip, (1.0, 1.0));
    assert!(backdrop.get_pixel(20, 16)[1] >= 160);
    layer.put_pixel(20, 16, Rgba([0; 4]));
    shadow.capture(&layer, clip, 1.0)?;
    assert_ne!(shadow.blurred, mask);
    Ok(())
}

#[test]
fn shadow_invalidates_on_scale_shape_and_filter_error() -> super::super::Result<()> {
    let layer = RgbaImage::from_fn(40, 40, |x, y| {
        Rgba([0, 0, 0, if x < 6 && y < 6 { 255 } else { 0 }])
    });
    let wide = Clip {
        left: 0,
        top: 0,
        right: 40,
        bottom: 20,
    };
    let tall = Clip {
        right: 20,
        bottom: 40,
        ..wide
    };
    let mut shadow = ContentShadow::default();
    for (clip, scale) in [(wide, 1.0), (wide, 1.5), (tall, 1.5)] {
        shadow.capture(&layer, clip, scale)?;
        let mut fresh = ContentShadow::default();
        fresh.capture(&layer, clip, scale)?;
        assert_eq!(shadow.blurred, fresh.blurred);
    }
    assert!(shadow.capture(&layer, Clip::default(), 1.5).is_err());
    shadow.capture(&layer, tall, 1.5)?;
    assert_eq!(shadow.blurred.len(), 800);
    assert!(shadow.blurred[0] > 0);
    Ok(())
}

#[test]
fn glass_artwork_rim_is_translucent_and_scales_with_the_cover() -> super::super::Result<()> {
    let mut renderer = Renderer::new(96, false)?;
    renderer.surface.fill(0);
    CoverPainter::bind(&mut renderer).thumbnail_rim((80.0, 80.0), 1.0, 1.0);
    assert_eq!(renderer.surface.get_pixel(80, 29)[3], 19);
    assert_eq!(renderer.surface.get_pixel(80, 30)[3], 0);
    assert_eq!(renderer.surface.get_pixel(29, 29)[3], 0);
    assert!(renderer.surface.get_pixel(33, 33)[3] > 0);
    CoverPainter::bind(&mut renderer).thumbnail_rim((80.0, 80.0), 0.5, 0.5);
    assert!(renderer.surface.get_pixel(80, 54)[3] > 0);
    assert_eq!(renderer.surface.get_pixel(80, 80)[3], 0);
    Ok(())
}

#[test]
fn translucent_glass_ink_preserves_the_backdrop_and_atlas_shadow() {
    let mut background = Rgba([40, 120, 80, 160]);
    glass_ink(&mut background, [255; 3], 0.0, 0.0);
    assert_eq!(background.0, [40, 120, 80, 160]);
    glass_ink(&mut background, [255; 3], 0.25, 0.5);
    assert_eq!(background.0, [84, 124, 104, 208]);
    glass_ink(&mut background, [255; 3], 0.0, 0.5);
    assert_eq!(background.0, [42, 62, 52, 232]);
}

#[test]
fn glass_progress_preserves_the_backdrop_outside_the_track() {
    let mut pixel = Rgba([50, 100, 150, 255]);
    let palette = MediaPalette::default();
    glass_progress(&mut pixel, 0.0, None, palette);
    assert_eq!(pixel.0, [50, 100, 150, 255]);
    glass_progress(&mut pixel, 1.0, None, palette);
    assert_eq!(pixel.0, [122, 154, 187, 255]);
    glass_progress(&mut pixel, 1.0, Some(1.0), palette);
    assert_eq!(pixel.0, [179, 179, 179, 255]);
}

#[test]
fn optimized_rows_match_the_scalar_outline_and_glow() -> crate::Result<()> {
    for island in [false, true] {
        let mut view = MainView::new(crate::Layout {
            island,
            widget: true,
        })?;
        let mut renderer = Renderer::new(120, island)?;
        let top = if island { 8.0 } else { 0.0 };
        view.toggle(0.0);
        for elapsed in [0., 18., 75., 185., 360., 600.] {
            let frame = view.frame(elapsed);
            renderer.cache.last_bounds = None;
            for (i, pixel) in renderer.surface.pixels_mut().enumerate() {
                *pixel = if i % 247 < 100 {
                    Rgba([26, 26, 26, 0])
                } else if i % 13 == 0 {
                    Rgba([15, 88, 250, 0])
                } else {
                    Rgba([0; 4])
                };
            }
            let mut expected = renderer.surface.clone();
            ShellPainter::bind(&mut renderer).shell(&frame, top);
            for (col, row, pixel) in expected.enumerate_pixels_mut() {
                let x = (f64::from(col) + 0.5 - f64::from(WIDTH) * renderer.scale / 2.0)
                    / renderer.scale;
                let y = (f64::from(row) + 0.5) / renderer.scale - top;
                let side = x.abs() - frame.width / 2.0;
                if side >= 31.0 || y >= frame.height + 24.0 {
                    *pixel = Rgba([0; 4]);
                    continue;
                }
                let coverage = |y| {
                    let ear = if island { 0.0 } else { ear_width(y) };
                    (0.5 - distance(side - ear, y, &frame, f64::from(island)) * renderer.scale)
                        .clamp(0.0, 1.0)
                };
                let face = coverage(y);
                let backing = coverage(y + 0.5);
                let mut alpha = face;
                if face < 1.0 {
                    let shadow = ShadowRow::new(y, &frame, f64::from(island));
                    alpha += (1.0 - face) * (backing + (1.0 - backing) * shadow.opacity(side));
                }
                composite(pixel, face, alpha, hover_glow(&frame, x, y));
            }
            for (x, y, actual) in renderer.surface.enumerate_pixels() {
                assert_eq!(
                    actual,
                    expected.get_pixel(x, y),
                    "at {x}/{y} t={elapsed} island={island}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn aligned_glyphs_match_scalar_sampling_with_fractional_offsets() -> crate::Result<()> {
    for dpi in [96, 120, 144] {
        let mut renderer = Renderer::new(dpi, false)?;
        let glyphs = main_atlas()?;
        for k in 0..8 {
            let x = 120.0 + f64::from(k) / 7.0;
            let y = if k == 0 { 4.0 } else { x };
            for tile in [
                Tile::icon(4),
                Tile::label(0),
                Tile::date(18, 0.94),
                Tile::month(12, 1.0),
            ] {
                renderer.surface.fill(0);
                TilePainter::bind(&mut renderer).rotated_tile((glyphs, tile), (x, y), 0.91);
                let reference = renderer.surface.clone();
                renderer.surface.fill(0);
                TilePainter::bind(&mut renderer).aligned_tile((glyphs, tile), (x, y), (0.91, None));
                assert!(renderer.surface == reference, "dpi={dpi}, offset={k}");
            }
        }
    }
    Ok(())
}

#[test]
fn interpolated_shadow_error_is_below_one_alpha_level() {
    for i in -24000..=20000 {
        let edge = f64::from(i) / 1000.0;
        assert!((shadow_alpha(edge) - band_alpha(edge)).abs() < 1.0 / 255.0);
    }
}

fn peak_rgb(surface: &RgbaImage, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> [u8; 3] {
    let mut best = [0u8; 3];
    for y in ys {
        for x in xs.clone() {
            let p = surface.get_pixel(x, y);
            if p[0] > best[0] {
                best = [p[0], p[1], p[2]];
            }
        }
    }
    best
}

fn crimson_view() -> crate::Result<MainView> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.enable_blur_effects = true;
    view.settings.enable_subject_blur = true;
    view.settings.show_media_art_background = true;
    view.settings.media_blur_brightness_boost = 2.0;
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Một Cái Ôm".into(),
        artist: "MCK".into(),
        is_playing: true,
        position_ticks: 46 * TICKS_PER_SECOND,
        duration_ticks: 202 * TICKS_PER_SECOND,
        ..Default::default()
    });
    view.playback
        .artwork
        .load_with_backdrop(crate::artwork::dark_crimson_cover(), 0.0)?;
    Ok(view)
}

#[test]
fn crimson_cover_tints_expanded_media_and_glows_dark_backdrop() -> crate::Result<()> {
    let mut view = crimson_view()?;
    view.toggle(0.0);
    view.frame(1100.0);
    let frame = view.frame(1700.0);
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let bg = peak_rgb(&ui.surface, 368..373, 60..90);
    assert!(bg[0] >= 18 && bg[0] > bg[1].saturating_mul(2));
    view.settings.show_media_art_background = false;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let bar = peak_rgb(&ui.surface, 376..410, 84..88);
    let time = peak_rgb(&ui.surface, 374..410, 98..112);
    let title = peak_rgb(&ui.surface, 374..480, 30..46);
    let play = peak_rgb(&ui.surface, 456..471, 115..129);
    assert!(bar[0] >= 140 && bar[0] > bar[1].saturating_mul(2));
    assert!(time[0] >= 140 && time[0] > time[1].saturating_mul(2));
    assert!(title[0] > title[1] && play[0] > play[1]);
    Ok(())
}

#[test]
fn crimson_cover_tints_compact_visualizer_and_receive_stays_neutral() -> crate::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let song = vnotch_rust::sys::m10::MediaSnapshot {
        track: "Một Cái Ôm".into(),
        is_playing: true,
        ..Default::default()
    };
    view.playback.update(song.clone());
    view.music.update(&song, 0.0);
    view.music.bars.heights = [0.85; 5];
    view.music.bars.opacity = 1.0;
    let cover = crate::artwork::dark_crimson_cover();
    view.playback.artwork.receive(0, Some(cover.clone()), 0.0);
    let mut ui = Renderer::new(96, false)?;
    let frame = view.frame(1000.0);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let neutral = peak_rgb(&ui.surface, 580..605, 6..24);
    assert!(neutral[0] > 100 && neutral[0] == neutral[1] && neutral[1] == neutral[2]);
    view.playback.artwork.receive(0, None, 1000.0);
    view.playback.artwork.load_with_backdrop(cover, 1000.0)?;
    view.frame(1000.0);
    let tinted_frame = view.frame(1600.0);
    ui.draw(&tinted_frame, &SYSTEMTIME::default(), &view)?;
    let tinted = peak_rgb(&ui.surface, 580..605, 6..24);
    assert!(tinted[0] >= 120 && tinted[0] > tinted[1].saturating_mul(2));
    Ok(())
}

#[test]
fn seek_hover_blurs_transport_icons_only_when_blur_effects_enabled() -> crate::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Sample".into(),
        is_playing: true,
        is_seek_enabled: true,
        duration_ticks: 100 * TICKS_PER_SECOND,
        ..Default::default()
    });
    view.toggle(0.0);
    view.frame(900.0);
    view.playback.hover(Some((200.0, 85.0)), 900.0, false);
    let frame = view.frame(1200.0);
    assert!(frame.transport.seek_hover > 0.5);
    let mut ui = Renderer::new(96, false)?;
    view.settings.enable_blur_effects = false;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let sharp = ui.surface.clone();
    view.settings.enable_blur_effects = true;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    assert!(ui.surface != sharp);
    let sharp_peak = peak_rgb(&sharp, 455..472, 114..130)[0];
    let blur_peak = peak_rgb(&ui.surface, 455..472, 114..130)[0];
    assert!(sharp_peak > 150);
    assert!(blur_peak < sharp_peak);
    assert_eq!(ui.surface.get_pixel(390, 38), sharp.get_pixel(390, 38));
    Ok(())
}

#[test]
fn outgoing_thumbnail_blur_applies_only_with_backdrop_and_setting() -> crate::Result<()> {
    let checker = RgbaImage::from_fn(64, 64, |x, y| {
        if (x / 4 + y / 4) % 2 == 0 {
            Rgba([240, 40, 40, 255])
        } else {
            Rgba([10, 10, 10, 255])
        }
    });
    let next = RgbaImage::from_pixel(64, 64, Rgba([20, 40, 220, 255]));
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.show_media_art_background = false;
    view.toggle(0.0);
    view.frame(800.0);
    view.playback.artwork.load_with_backdrop(checker, 800.0)?;
    view.playback.artwork.start_pending_out_blur(900.0, false);
    view.playback.artwork.load_with_backdrop(next, 1000.0)?;
    let frame = view.frame(1180.0);
    let mut ui = Renderer::new(96, false)?;
    view.settings.enable_blur_effects = false;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let sharp = ui.surface.clone();
    view.settings.enable_blur_effects = true;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    assert!(ui.surface != sharp);
    Ok(())
}

#[test]
fn compact_volume_morph_blurs_cover_only_when_enabled() -> crate::Result<()> {
    let checker = RgbaImage::from_fn(64, 64, |x, y| {
        if (x / 4 + y / 4) % 2 == 0 {
            Rgba([240, 60, 60, 255])
        } else {
            Rgba([10, 10, 10, 255])
        }
    });
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.playback.artwork.load_with_backdrop(checker, 0.0)?;
    let mut frame = view.frame(1000.0);
    frame.music = Some(crate::compact_music::Pose {
        alpha: 0.5,
        cover_alpha: 0.5,
        cover_scale: 0.9,
        axes: (1.0, 1.0),
        hide_cover: false,
    });
    frame.volume = Some(crate::volume::Pose {
        level: 0.5,
        alpha: 0.5,
        ..crate::volume::Pose::default()
    });
    let mut ui = Renderer::new(96, false)?;
    view.settings.enable_blur_effects = false;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let sharp = ui.surface.clone();
    view.settings.enable_blur_effects = true;
    ui.configure(&view.settings);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    assert!(ui.surface != sharp);
    Ok(())
}

fn mck_120_dpi_view() -> crate::Result<MainView> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let mut data = view.settings.clone_clean();
    data.notch_style = "default".into();
    data.enable_dynamic_island_mode = false;
    data.enable_blur_effects = true;
    data.show_media_art_background = true;
    data.enable_subject_blur = true;
    data.media_blur_brightness_boost = 2.0;
    data.expanded_widget = "clock".into();
    data.visible_nav_tabs = "Media,Secondary,Timer,AudioMixer,Camera,AiUsage".into();
    view.load_settings(&data);
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Một Cái Ôm - MCK".into(),
        artist: "MCK // Nger".into(),
        is_playing: true,
        is_seek_enabled: true,
        position_ticks: 46 * TICKS_PER_SECOND,
        duration_ticks: 202 * TICKS_PER_SECOND,
        ..Default::default()
    });
    view.playback
        .artwork
        .load_with_backdrop(crate::artwork::dark_crimson_cover(), 0.0)?;
    Ok(view)
}

fn maybe_save_mck_proof(rest: &RgbaImage, hovered: &RgbaImage, summary: &str) -> crate::Result<()> {
    let Ok(dir) = std::env::var("VNOTCH_SAVE_MEDIA_PROOF_DIR") else {
        return Ok(());
    };
    let root = std::path::Path::new(&dir);
    rest.save(root.join("media_color_blur_verified.png"))?;
    hovered.save(root.join("media_seek_hover_blur_verified.png"))?;
    std::fs::write(root.join("media_proof_metrics.txt"), summary)?;
    Ok(())
}

fn verify_mck_proof_pixels(
    rest: &RgbaImage,
    hovered: &RgbaImage,
    hovered_sharp: &RgbaImage,
    palette: MediaPalette,
) -> String {
    assert_eq!(rest.get_pixel(312, 2)[3], 255);
    assert_eq!(rest.get_pixel(917, 2)[3], 255);
    for slot in 0..6u32 {
        let cx = 346 + slot * 32;
        assert!(peak_rgb(rest, (cx - 10)..(cx + 12), 10..26)[0] > 80);
    }
    let bar = peak_rgb(rest, 470..512, 105..110);
    let t0 = peak_rgb(rest, 468..505, 123..139);
    let t1 = peak_rgb(rest, 655..691, 123..139);
    let title = peak_rgb(rest, 468..685, 37..56);
    let glow = peak_rgb(rest, 460..466, 75..112);
    let rest_ctl = peak_rgb(rest, 568..590, 142..163);
    let hover_sharp = peak_rgb(hovered_sharp, 568..590, 142..163);
    let hover_blur = peak_rgb(hovered, 568..590, 142..163);
    assert!(bar[0] > bar[1].saturating_add(40) && bar[0] > bar[2].saturating_add(40));
    assert!(t0[0] > t0[2].saturating_add(25) && t1[0] > t1[2].saturating_add(25));
    assert!(title[0] > title[1] && rest_ctl[0] > rest_ctl[1]);
    assert!(glow[0] >= 18 && glow[0] > glow[2].saturating_add(8));
    assert!(hover_blur[0] < hover_sharp[0] && hovered != hovered_sharp);
    format!(
        "ears=({},{}) bar={bar:?} t0={t0:?} t1={t1:?} title={title:?} glow={glow:?} rest_ctl={rest_ctl:?} hover_sharp={hover_sharp:?} hover_blur={hover_blur:?} palette={palette:?}\n",
        rest.get_pixel(312, 2)[3],
        rest.get_pixel(917, 2)[3],
    )
}

#[test]
fn mck_120_dpi_media_color_blur_and_seek_hover_proof() -> crate::Result<()> {
    let mut view = mck_120_dpi_view()?;
    view.toggle(0.0);
    view.frame(1100.0);
    let mut frame = view.frame(1700.0);
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 24,
        wHour: 10,
        wMinute: 10,
        wSecond: 30,
        ..Default::default()
    };
    let mut ui = Renderer::new(120, false)?;
    ui.configure(&view.settings);
    ui.draw(&frame, &time, &view)?;
    let rest = ui.surface.clone();
    frame.transport.seek_hover = 1.0;
    ui.configure(&view.settings);
    ui.draw(&frame, &time, &view)?;
    let hovered = ui.surface.clone();
    view.settings.enable_blur_effects = false;
    ui.configure(&view.settings);
    ui.draw(&frame, &time, &view)?;
    let summary = verify_mck_proof_pixels(&rest, &hovered, &ui.surface, frame.transport.palette);
    maybe_save_mck_proof(&rest, &hovered, &summary)
}

#[test]
fn battery_glyph_scales_around_center_and_pip_and_day_text_render() -> crate::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let pose = crate::battery::Pose {
        fill: 0.75,
        label: Some(75),
        ..Default::default()
    };
    ui.surface.fill(0);
    ChromePainter::bind(&mut ui).battery_glyph(pose, (200.0, 40.0), (1.0, 1.0))?;
    let normal = ui.surface.clone();
    ui.surface.fill(0);
    ChromePainter::bind(&mut ui).battery_glyph(pose, (200.0, 40.0), (1.0, 1.10))?;
    assert_ne!(ui.surface, normal);
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "digitalclock".into();
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Video".into(),
        is_playing: true,
        is_picture_in_picture: true,
        ..Default::default()
    });
    view.toggle(0.0);
    let frame = view.frame(1000.0);
    assert!(frame.pip_alpha > 0.99);
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 24,
        ..Default::default()
    };
    ui.configure(&view.settings);
    ui.draw(&frame, &time, &view)?;
    assert!(ui.surface.pixels().any(|p| p[0] > 180));
    Ok(())
}

fn rect_peak_luma(img: &RgbaImage, [x0, y0, x1, y1]: [u32; 4]) -> u8 {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| img.get_pixel(x, y)[0]))
        .max()
        .unwrap_or(0)
}

#[test]
fn ethernet_header_cells_preserve_aspect_ratio_and_full_alpha() -> crate::Result<()> {
    let header = network_header_icons()?;
    for cell in [1_u32, 2_u32] {
        let (mut min_x, mut max_x, mut min_y, mut max_y, mut max_a) = (80, 0, 80, 0, 0_u8);
        for y in 0..80 {
            for x in 0..80 {
                let a = header.get_pixel(cell * 80 + x, y)[0];
                if a > 0 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                    max_a = max_a.max(a);
                }
            }
        }
        assert!(
            max_x - min_x > max_y - min_y,
            "ethernet cell {cell} must stay wider than tall"
        );
        assert_eq!(max_a, 255);
    }
    Ok(())
}

#[test]
fn control_center_status_and_settings_icons_render_full_bright_at_rest() -> crate::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let mut frame = view.frame(1000.0);
    frame.controls.hover = [0.0; 5];
    frame.network_icon = Some(2);
    frame.battery = crate::battery::Pose {
        fill: 1.0,
        ..Default::default()
    };
    let right = f64::from(WIDTH) * 0.5 + frame.width * 0.5;
    ui.surface.fill(0);
    ChromePainter::bind(&mut ui).status(&frame, 8.0, right)?;
    ChromePainter::bind(&mut ui).settings(&frame, 8.0, (right, frame.width));
    for id in 0..5 {
        let offset = frame.battery.offset(&ui.controls, id).unwrap_or(0.0);
        let cx = vnotch_core::platform::round_to_i32_ties_even(right - offset).cast_unsigned();
        let peak = rect_peak_luma(&ui.surface, [cx - 12, 10, cx + 12, 34]);
        assert!(peak >= 250, "control center icon {id} peak {peak} < 250");
    }
    Ok(())
}

#[test]
fn tray_interior_fast_path_matches_full_redraw_pixel_for_pixel() -> crate::Result<()> {
    for island in [false, true] {
        let mut view = MainView::new(crate::Layout {
            island,
            widget: true,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Secondary, 1000.0);
        view.tray.data = crate::compare::sample_cards();
        view.tray.width = 624.0;
        view.tray.settle_motion();
        let frame1 = view.frame(2000.0);
        let mut fast = Renderer::new(120, island)?;
        let time = SYSTEMTIME::default();
        fast.draw(&frame1, &time, &view)?;
        assert!(fast.cache.tray_shell.is_some());
        view.tray.scroll_clamped((140.0, 90.0), 624.0, 2000.0);
        view.tray.step(2016.0, 624.0);
        let frame2 = view.frame(2016.0);
        fast.draw(&frame2, &time, &view)?;
        let mut reference = Renderer::new(120, island)?;
        reference.draw(&frame2, &time, &view)?;
        if fast.surface != reference.surface {
            let first = fast
                .surface
                .enumerate_pixels()
                .find(|&(x, y, p)| p != reference.surface.get_pixel(x, y))
                .map(|(x, y, p)| (x, y, p.0, reference.surface.get_pixel(x, y).0));
            panic!("tray fast-path mismatch (island={island}): {first:?}");
        }
        assert!(fast.dirty.bottom < reference.dirty.bottom);
    }
    Ok(())
}

#[test]
fn widgets_animating_tracks_usage_view_entrance_number_flow_and_hide() -> crate::Result<()> {
    let mut renderer = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.enable_ai_usage_monitoring = false;
    view.settings.ai_usage_motion_intensity = 100;
    view.navigate(NotchView::AiUsage, 1000.0);

    let frame = view.frame(1620.0);
    assert!(!view.running());
    renderer.configure(&view.settings);
    renderer.draw(&frame, &Default::default(), &view)?;
    assert!(renderer.widgets_animating(1620.0) && renderer.widgets_animating(1684.0));
    assert!(!renderer.widgets_animating(1685.0));

    let settled = view.frame(2000.0);
    renderer.draw(&settled, &Default::default(), &view)?;
    assert!(!renderer.widgets_animating(2000.0));

    if let Some(usage) = renderer.panels.usage.as_mut() {
        usage.trigger_quota_flow_for_test("10%", "25%", 2100.0);
    }
    assert!(renderer.widgets_animating(2599.0) && !renderer.widgets_animating(2600.0));

    if let Some(usage) = renderer.panels.usage.as_mut() {
        usage.trigger_quota_flow_for_test("25%", "40%", 2700.0);
    }
    view.set_reduced(true);
    view.navigate(NotchView::Compact, 2750.0);
    renderer.draw(&view.frame(2750.0), &Default::default(), &view)?;
    assert!(!renderer.widgets_animating(2750.0));
    Ok(())
}

#[test]
fn calendar_applies_single_hover_scale_and_dims_greeting_caption() -> crate::Result<()> {
    let mut renderer = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "calendar".into();
    view.toggle(0.0);
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 4,
        wDay: 7,
        ..Default::default()
    };
    let frame = view.frame(1000.0);
    renderer.configure(&view.settings);
    renderer.draw(&frame, &time, &view)?;
    let base = renderer.surface.clone();

    let mut dup = frame;
    dup.widget_hover = 1.0;
    renderer.draw(&dup, &time, &view)?;
    assert!(renderer.surface == base);

    let greeting_box = [614, 108, 714, 127];
    let rest_peak = rect_peak_luma(&base, greeting_box);
    assert!(rest_peak > 120);

    if let Some(widgets) = renderer.widgets_mut() {
        assert!(widgets.hover.set(true, "calendar", (1000.0, true)));
    }
    renderer.draw(&frame, &time, &view)?;
    let hovered_peak = rect_peak_luma(&renderer.surface, greeting_box);
    assert!(hovered_peak < rest_peak);
    assert!((f64::from(hovered_peak) - f64::from(rest_peak) * 0.85).abs() <= 3.0);
    Ok(())
}

fn setup_live_lyrics(view: &mut MainView) -> crate::Result<()> {
    use vnotch_core::lyrics::{LyricFormatKind, parse_lyrics};
    use vnotch_rust::sys::m10::{MediaEvent, MediaSnapshot};

    view.toggle(0.0);
    let snap = MediaSnapshot {
        track: "Track".into(),
        position_ticks: 10_000_000,
        duration_ticks: 180 * TICKS_PER_SECOND,
        ..Default::default()
    };
    view.playback.update(snap.clone());
    view.playback.lyrics.set_active_for_test(true);
    assert!(view.playback.lyrics.receive(MediaEvent::LyricsCompleted {
        job_id: 1,
        provider: "test".into(),
        lyrics: Some(parse_lyrics(
            b"[00:01.00]Hello",
            false,
            LyricFormatKind::Lrc
        )?),
    }));
    view.playback.lyrics.reconcile(
        0,
        &snap,
        crate::lyrics::Presentation {
            expanded: true,
            reduced: false,
        },
    );
    view.playback.lyrics.sample(10_000_000, 1000.0);
    view.playback.lyrics.sample(10_000_000, 1500.0);
    Ok(())
}

#[test]
fn calendar_applies_single_lyrics_opacity_without_widget_hover_leak() -> crate::Result<()> {
    let mut renderer = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: false,
    })?;
    setup_live_lyrics(&mut view)?;
    let settled_frame = view.frame(1500.0);
    renderer.configure(&view.settings);
    renderer.draw(&settled_frame, &Default::default(), &view)?;
    let settled = renderer.surface.clone();
    let lyrics_box = [575, 40, 710, 130];
    let settled_peak = rect_peak_luma(&settled, lyrics_box);
    assert!(settled_peak > 150);

    let _ = crate::widgets::Widgets::get(&mut renderer.widgets, 96)?;
    if let Some(widgets) = renderer.widgets_mut() {
        widgets.hover.set(true, "calendar", (1500.0, true));
    }
    renderer.draw(&settled_frame, &Default::default(), &view)?;
    assert!(renderer.surface == settled);

    view.playback.lyrics.hide_at(2000.0);
    view.playback.lyrics.sample(10_000_000, 2220.0);
    let mut mid_frame = view.frame(2220.0);
    mid_frame.lyrics_blend = 0.5;
    let alpha = view.playback.lyrics.container_alpha(2220.0);
    renderer.draw(&mid_frame, &Default::default(), &view)?;
    let mid_peak = rect_peak_luma(&renderer.surface, lyrics_box);
    let expected = f64::from(settled_peak) * alpha;
    let doubled = expected * alpha;
    assert!(
        (f64::from(mid_peak) - expected).abs() <= 12.0,
        "mid_peak={mid_peak} settled_peak={settled_peak} alpha={alpha:.4} expected={expected:.2} doubled={doubled:.2}"
    );
    assert!(
        f64::from(mid_peak) > doubled + 15.0,
        "double-applied opacity: mid_peak={mid_peak} expected={expected:.2} doubled={doubled:.2}"
    );
    mid_frame.lyrics_blend = 1.0;
    renderer.draw(&mid_frame, &Default::default(), &view)?;
    assert_eq!(rect_peak_luma(&renderer.surface, lyrics_box), mid_peak);
    Ok(())
}

#[test]
fn calendar_widget_opacity_ignores_duplicate_lyrics_blend_factor() -> crate::Result<()> {
    let mut renderer = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "calendar".into();
    view.toggle(0.0);
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 4,
        wDay: 7,
        ..Default::default()
    };
    let mut frame = view.frame(1000.0);
    renderer.configure(&view.settings);
    renderer.draw(&frame, &time, &view)?;
    let expected = renderer.surface.clone();

    frame.lyrics_blend = 0.5;
    renderer.draw(&frame, &time, &view)?;
    assert!(renderer.surface == expected);
    Ok(())
}
