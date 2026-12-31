use super::atlas::atlas_samples;
use super::backdrop::BackdropPainter;
use super::backdrop::{BackdropLayers, backdrop_row_paint};
use super::calendar::CalendarPass;
use super::chrome::ChromePainter;
use super::content_shadow::ContentShadow;
use super::cover::CoverPainter;
use super::cover::volume_cover_blur;
use super::layers::{blur_rgba_layer, blur_shadow, composite_over};
use super::lyrics::LyricsPass;
use super::redraw::StaticScene;
use super::sampling::blend_artwork;
use super::shadow::{GlassShadow, ShadowRow};
use super::shell::ShellPainter;
use super::spectrum::SpectrumLayer;
use super::tiles::TilePainter;
use super::transport::TransportPainter;
use super::transport::{paint_progress_sample, progress_fill_coverage};
use super::viewport::{BackdropMask, CoverBounds};
use super::{HEIGHT, Renderer, WIDTH, media_content_width};
use crate::clock::Clip;
use crate::media::MediaPalette;
use crate::motion::{Frame, MainView};
use crate::text::Font;
use image::{Rgba, RgbaImage};
use vnotch_core::platform::NotchView;
use windows_sys::Win32::Foundation::SYSTEMTIME;

#[test]
fn atlas_samples_clamps_ulp_boundary_inside_last_icon_tile() {
    let near_end = f64::from_bits(36.0_f64.to_bits() - 1);
    let samples = atlas_samples(near_end - 18.0, 0.0, 36.0, 540.0);
    assert_eq!(samples, [2303; 4]);
}

#[test]
fn marquee_static_fast_path_matches_full_redraw() -> super::super::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Very Long Song Title That Exceeds Media Viewport Width".into(),
        artist: "M83".into(),
        is_playing: true,
        ..Default::default()
    });
    view.toggle(0.0);
    let first = view.frame(1000.0);
    let next = view.frame(2800.0);
    assert!(next.transport.text[0].incoming.x < -1.0);
    let time = SYSTEMTIME::default();
    let mut cached = Renderer::new(120, false)?;
    cached.draw(&first, &time, &view)?;
    cached.draw(&next, &time, &view)?;
    let mut fresh = Renderer::new(120, false)?;
    fresh.draw(&next, &time, &view)?;
    assert_eq!(cached.surface, fresh.surface);
    Ok(())
}

#[test]
fn indeterminate_progress_shimmer_brightens_track_pixels() {
    let mut pose = crate::media::TransportPose::default();
    let mut idle = Rgba([0, 0, 0, 255]);
    paint_progress_sample(&mut idle, (10.0, 0.0, 1.0), (1.0, false), &pose);
    assert_eq!(idle.0, [38, 38, 38, 255]);
    pose.indeterminate_alpha = Some(0.8);
    let mut live = Rgba([0, 0, 0, 255]);
    paint_progress_sample(&mut live, (10.0, 0.0, 1.0), (1.0, false), &pose);
    assert!(live.0[0] > 200);
    let mut glass = Rgba([0, 0, 0, 0]);
    pose.indeterminate_alpha = Some(0.55);
    paint_progress_sample(&mut glass, (10.0, 0.0, 1.0), (1.0, true), &pose);
    assert!(glass.0[0] > 100 && glass.0[3] > 100);
}

#[test]
fn progress_fill_coverage_is_continuous_on_left_cap_near_zero() {
    assert_eq!(progress_fill_coverage(-0.25, 0.0, 1.0), 0.0);
    let tiny = progress_fill_coverage(-0.25, 0.001, 1.0);
    assert!(tiny > 0.0 && tiny < 0.01);
    assert!((progress_fill_coverage(5.0, 10.0, 1.0) - 1.0).abs() < 1e-9);
    assert!((progress_fill_coverage(10.0, 10.0, 1.0) - 0.5).abs() < 1e-9);
}

fn checker_cover(light: [u8; 4], dark: [u8; 4]) -> RgbaImage {
    RgbaImage::from_fn(64, 64, |x, y| {
        if (x / 4 + y / 4) % 2 == 0 {
            Rgba(light)
        } else {
            Rgba(dark)
        }
    })
}

fn compact_music_view(island: bool, track: &str) -> super::super::Result<MainView> {
    let mut view = MainView::new(crate::Layout {
        island,
        widget: true,
    })?;
    view.settings.enable_dynamic_island_mode = island;
    let song = vnotch_rust::sys::m10::MediaSnapshot {
        track: track.into(),
        is_playing: true,
        ..Default::default()
    };
    view.playback.update(song.clone());
    view.music.update(&song, 0.0);
    Ok(view)
}

fn region_peak(image: &RgbaImage, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> u8 {
    let mut peak = 0_u8;
    for y in ys {
        for x in xs.clone() {
            peak = peak.max(image.get_pixel(x, y)[0]);
        }
    }
    peak
}

fn settle_paused_bars(view: &mut MainView, start: f64) {
    for step in 1..=180 {
        let now = start + f64::from(step) * 16.0;
        view.frame(now);
        view.music.bars.advance(now, false, Default::default());
    }
}

fn draw_with_blur(
    ui: &mut Renderer,
    view: &mut MainView,
    frame: &Frame,
    blur: bool,
) -> super::super::Result<RgbaImage> {
    view.settings.enable_blur_effects = blur;
    ui.configure(&view.settings);
    ui.draw(frame, &SYSTEMTIME::default(), view)?;
    Ok(ui.surface.clone())
}

fn draw_frame(ui: &mut Renderer, view: &mut MainView, now: f64) -> super::super::Result<RgbaImage> {
    let frame = view.frame(now);
    ui.draw(&frame, &SYSTEMTIME::default(), view)?;
    Ok(ui.surface.clone())
}

#[test]
fn compact_music_ink_meets_contrast_on_custom_fills() {
    let mut settings = vnotch_core::settings::NotchSettings::default();
    let mut style = super::shell::ShellStyle::default();
    for fill in [
        "#000000", "#676767", "#777777", "#FFFF00", "#F0F0F0", "#FFFFFF",
    ] {
        fill.clone_into(&mut settings.notch_fill_color);
        style.configure_appearance(&settings);
        let contrast =
            vnotch_core::imaging::palette::get_contrast_ratio(style.compact_ink, style.fill);
        assert!(contrast >= 4.5, "{fill} has contrast {contrast}");
    }
}

#[test]
fn compact_labels_stay_legible_on_light_fills() -> crate::Result<()> {
    for (island, fill) in [(false, "#FFFFFF"), (true, "#F0F0F0")] {
        let mut view = compact_music_view(island, "Compact Music")?;
        fill.clone_into(&mut view.settings.notch_fill_color);
        let mut ui = Renderer::new(96, island)?;
        ui.configure(&view.settings);
        view.frame(1000.0);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let frame = view.frame(1500.0);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let top = super::viewport::Viewport::from_renderer(&ui).shell_top(&frame);
        let row = crate::compact_music::compact_row_top(&frame, island, 1.0);
        let y = crate::canvas::pixel_bound(top + row + if island { 32.0 } else { 38.0 });
        let left = crate::canvas::pixel_bound((f64::from(WIDTH) - frame.width) * 0.5);
        let has_ink = |image: &RgbaImage, x, y| {
            (y..y + 12).any(|row| (x..x + 48).any(|col| image.get_pixel(col, row)[0] < 100))
        };
        assert!(has_ink(&ui.surface, left + 20, y));
        assert!(view.clipboard_peek(1600.0));
        let copied = view.frame(2100.0);
        assert!(copied.peek.is_some_and(|peek| peek.text_alpha > 0.99));
        ui.draw(&copied, &SYSTEMTIME::default(), &view)?;
        let left = crate::canvas::pixel_bound((f64::from(WIDTH) - copied.width) * 0.5);
        let center = crate::compact_music::compact_row_center_y(&copied, island, 1.0);
        assert!(has_ink(
            &ui.surface,
            left + 14,
            crate::canvas::pixel_bound(top + center - 5.0)
        ));
    }
    Ok(())
}

#[test]
fn compact_music_draws_and_clips_hovered_title_for_notch_and_island() -> super::super::Result<()> {
    let cover = RgbaImage::from_pixel(32, 32, Rgba([240, 40, 40, 255]));
    let pb = crate::canvas::pixel_bound;
    for island in [false, true] {
        let mut view = compact_music_view(
            island,
            "A Very Long Compact Title That Should Clip Inside Shell",
        )?;
        view.playback
            .artwork
            .load_with_backdrop(cover.clone(), 0.0)?;
        let mut ui = Renderer::new(96, island)?;
        ui.configure(&view.settings);
        view.frame(1000.0);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let hovered = view.frame(2500.0);
        ui.draw(&hovered, &SYSTEMTIME::default(), &view)?;
        let (left, top) = (
            (f64::from(WIDTH) - hovered.width) * 0.5,
            if island { 8.0 } else { 0.0 },
        );
        let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
        let (sx, sy) = (
            pb(left + geom.cover_rect[0] + 24.0),
            pb(top + geom.cover_rect[1] + 14.0),
        );
        assert!(ui.surface.get_pixel(sx, sy)[0] > 180);
        let row_top = crate::compact_music::compact_row_top(&hovered, island, 1.0);
        let title_top = pb(top + row_top + if island { 32.0 } else { 38.0 });
        let xs = pb(left + geom.inset)..pb(left + hovered.width - geom.inset);
        assert!(region_peak(&ui.surface, xs, title_top..pb(top + hovered.height)) > 120);
        assert_eq!(ui.surface.get_pixel(pb(left + 2.0), title_top + 6)[0], 0);
    }
    Ok(())
}

#[test]
fn compact_marquee_redraws_on_pause_track_change_and_reduced_motion() -> super::super::Result<()> {
    let mut view = compact_music_view(
        false,
        "An Overflowing Compact Track Title That Scrolls While Paused",
    )?;
    let mut song = view.playback.snapshot.clone();
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    song.is_playing = false;
    view.playback.update(song.clone());
    view.music.update(&song, 1000.0);
    settle_paused_bars(&mut view, 1000.0);
    view.music.set_thumbnail_hovered(true, 4000.0);
    assert!(view.needs_timer());
    let paused_a = draw_frame(&mut ui, &mut view, 4500.0)?;
    let paused_b = draw_frame(&mut ui, &mut view, 6200.0)?;
    assert_ne!(paused_a, paused_b);
    song.track = "Second Completely Different Long Track Name For Marquee".into();
    view.playback.update(song.clone());
    view.music.update(&song, 6300.0);
    assert_ne!(draw_frame(&mut ui, &mut view, 6350.0)?, paused_b);
    let scrolling = draw_frame(&mut ui, &mut view, 8000.0)?;
    view.set_reduced(true);
    assert_ne!(draw_frame(&mut ui, &mut view, 8000.0)?, scrolling);
    assert!(!view.needs_timer());
    view.set_reduced(false);
    assert!(view.needs_timer());
    let resumed = draw_frame(&mut ui, &mut view, 8100.0)?;
    assert_ne!(draw_frame(&mut ui, &mut view, 9800.0)?, resumed);
    Ok(())
}

#[test]
fn compact_bars_use_volume_visualizer_alpha_even_when_cover_alpha_is_zero()
-> super::super::Result<()> {
    let mut view = compact_music_view(false, "Volume Fade")?;
    let levels = vnotch_rust::sys::m07::seqlock::AudioLevelsSnapshot {
        is_active: 1,
        has_fresh_audio: 1,
        levels: [0.9; 5],
        ..Default::default()
    };
    for step in 1..=30 {
        view.music
            .bars
            .advance(f64::from(step) * 16.0, true, levels);
    }
    let mut ui = Renderer::new(96, false)?;
    let mut frame = view.frame(1000.0);
    frame.music = Some(crate::compact_music::Pose {
        alpha: 0.0,
        cover_alpha: 0.0,
        cover_scale: 0.76,
        axes: (1.0, 1.0),
        hide_cover: false,
    });
    frame.volume = Some(crate::volume::Pose {
        alpha: 0.0,
        visualizer_alpha: 0.85,
        ..Default::default()
    });
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    let left = (f64::from(WIDTH) - frame.width) * 0.5;
    let bar_x = crate::canvas::pixel_bound(left + frame.width - 26.0);
    let bar_end = crate::canvas::pixel_bound(left + frame.width);
    let peak_only_bars = region_peak(&ui.surface, bar_x..bar_end, 4..26);
    assert!(peak_only_bars > 80);
    frame.music.as_mut().unwrap().alpha = 0.2;
    frame.volume.as_mut().unwrap().visualizer_alpha = 0.15;
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    assert!(region_peak(&ui.surface, bar_x..bar_end, 4..26) < peak_only_bars);
    Ok(())
}

#[test]
fn spectrum_cache_is_blocked_during_hover_volume_and_artwork_transitions()
-> super::super::Result<()> {
    let mut view = compact_music_view(false, "Cache Check")?;
    view.settings.corner_radius = 16;
    view.settings.enable_notch_border = false;
    view.load_settings(&view.settings.clone_clean());
    let cover_a = checker_cover([240, 40, 40, 255], [20, 20, 20, 255]);
    let cover_b = checker_cover([40, 80, 240, 255], [20, 20, 20, 255]);
    view.playback.artwork.load_with_backdrop(cover_a, 0.0)?;
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    ui.draw(&view.frame(1000.0), &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_some());
    view.music.set_thumbnail_hovered(true, 1100.0);
    let hover_frame = view.frame(1150.0);
    assert!(!SpectrumLayer::bind(&mut ui).redraw(
        &hover_frame,
        &view.music,
        &view.playback.artwork
    )?);
    ui.draw(&hover_frame, &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_none());
    view.music.cancel_thumbnail_hover(1200.0);
    let settled = view.frame(2000.0);
    ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_some());
    let mut vol = settled;
    vol.volume = Some(crate::volume::Pose::default());
    assert!(!SpectrumLayer::bind(&mut ui).redraw(&vol, &view.music, &view.playback.artwork)?);
    ui.draw(&vol, &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_none());
    ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_some());
    view.playback.artwork.start_pending_out_blur(2100.0, false);
    ui.draw(&view.frame(2150.0), &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_none());
    view.playback.artwork.load_with_backdrop(cover_b, 2200.0)?;
    ui.draw(&view.frame(2300.0), &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_none());
    Ok(())
}

#[test]
fn pending_and_incoming_artwork_blur_only_blurs_outgoing_cover() -> super::super::Result<()> {
    let cover_a = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
    let cover_b = checker_cover([20, 220, 60, 255], [10, 10, 10, 255]);
    for expanded in [false, true] {
        let mut view = compact_music_view(false, "Blur Track")?;
        view.settings.show_media_art_background = false;
        if expanded {
            view.toggle(0.0);
            view.frame(800.0);
        }
        view.playback
            .artwork
            .load_with_backdrop(cover_a.clone(), 0.0)?;
        let mut ui = Renderer::new(96, false)?;
        view.playback.artwork.start_pending_out_blur(1000.0, false);
        let pending = view.frame(1150.0);
        let pending_sharp = draw_with_blur(&mut ui, &mut view, &pending, false)?;
        let pending_blur = draw_with_blur(&mut ui, &mut view, &pending, true)?;
        assert_ne!(pending_blur, pending_sharp);
        view.playback
            .artwork
            .load_with_backdrop(cover_b.clone(), 1150.0)?;
        let arrival = view.frame(1150.0);
        let arrival_sharp = draw_with_blur(&mut ui, &mut view, &arrival, false)?;
        let arrival_blur = draw_with_blur(&mut ui, &mut view, &arrival, true)?;
        assert_ne!(arrival_blur, arrival_sharp);
        let incoming_only = view.frame(1710.0);
        let in_sharp = draw_with_blur(&mut ui, &mut view, &incoming_only, false)?;
        let in_blur = draw_with_blur(&mut ui, &mut view, &incoming_only, true)?;
        assert_eq!(in_blur, in_sharp);
    }
    Ok(())
}

#[test]
fn compact_music_box_blurs_when_volume_media_blur_exceeds_threshold() -> super::super::Result<()> {
    let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
    let mut view = compact_music_view(false, "Volume Blur")?;
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let mut ui = Renderer::new(96, false)?;
    let mut frame = view.frame(1000.0);
    frame.volume = Some(crate::volume::Pose {
        alpha: 0.5,
        visualizer_alpha: 0.8,
        media_blur: 0.0,
        ..Default::default()
    });
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    let sharp = ui.surface.clone();
    frame.volume.as_mut().unwrap().media_blur = 6.0;
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    assert_ne!(ui.surface, sharp);
    Ok(())
}

#[test]
fn lifted_nav_tab_casts_soft_blurred_drop_shadow() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let mut frame = Frame {
        page: NotchView::Media,
        width: 480.0,
        height: 147.0,
        nav_alpha: 1.0,
        ..Default::default()
    };
    frame.icons[0] = crate::navigation::Icon {
        offset: 0.0,
        lift: 1.0,
        opacity: 1.0,
        visible: true,
        ..Default::default()
    };
    ui.surface.fill(200);
    let before = ui.surface.clone();
    ChromePainter::bind(&mut ui).nav_tabs(&frame, 252.0, 0.0);
    let darkened = ui
        .surface
        .pixels()
        .zip(before.pixels())
        .filter(|(a, b)| a[0] < b[0] && a[0] > 0)
        .count();
    assert!(darkened > 20);
    Ok(())
}

#[test]
fn continuous_island_morph_shadow_interpolates_between_notch_and_island() {
    let frame = Frame {
        width: 240.0,
        height: 36.0,
        radius: 16.0,
        ..Default::default()
    };
    let notch = ShadowRow::new(4.0, &frame, 0.0).opacity(2.0);
    let half = ShadowRow::new(4.0, &frame, 0.5).opacity(2.0);
    let island = ShadowRow::new(4.0, &frame, 1.0).opacity(2.0);
    assert!(notch > half && half > island);
}

#[test]
fn blend_artwork_and_blurred_patch_preserve_alpha_for_dark_covers() -> super::super::Result<()> {
    let mut black_dst = Rgba([0, 0, 0, 0]);
    blend_artwork(&mut black_dst, Rgba([0, 0, 0, 255]), 1.0);
    assert_eq!(black_dst.0, [0, 0, 0, 255]);
    let mut semi_dst = Rgba([0, 0, 0, 0]);
    blend_artwork(&mut semi_dst, Rgba([200, 100, 50, 255]), 0.5);
    assert_eq!(semi_dst.0, [100, 50, 25, 128]);
    let mut ui = Renderer::new(96, false)?;
    ui.surface.fill(0);
    let mut patch = RgbaImage::new(24, 24);
    for y in 4..20 {
        for x in 4..20 {
            patch.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    blur_rgba_layer(&mut patch, &mut ui.scratch.blur_scratch, [1, 1, 1]);
    composite_over(&mut ui.surface, &patch, (16, 16), true);
    assert!(ui.surface.get_pixel(28, 28)[3] > 200);
    Ok(())
}

#[test]
fn static_scene_ineligible_while_artwork_animates_or_blurs() -> super::super::Result<()> {
    let mut view = compact_music_view(false, "Clock Artwork")?;
    view.settings.expanded_widget = "clock".into();
    view.toggle(0.0);
    let time = SYSTEMTIME::default();
    assert!(StaticScene::new(&view.frame(1000.0), &time, &view).is_some());
    let cover = RgbaImage::from_pixel(32, 32, Rgba([200, 80, 40, 255]));
    view.playback.artwork.load_with_backdrop(cover, 1000.0)?;
    view.playback.artwork.start_pending_out_blur(1050.0, false);
    assert!(StaticScene::new(&view.frame(1100.0), &time, &view).is_none());
    Ok(())
}

#[test]
fn flying_cover_draws_pin_and_shadow_and_hides_stationary_pins() -> super::super::Result<()> {
    let cover = RgbaImage::from_pixel(32, 32, Rgba([220, 40, 40, 255]));
    let mut view = compact_music_view(false, "Flying Pin")?;
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let mut ui = Renderer::new(96, false)?;
    let mut frame = view.frame(1000.0);
    (frame.content_alpha, frame.cover_alpha, frame.pin) = (1.0, 1.0, 1.0);
    let flying = crate::motion::FlyingCover {
        center: (-40.0, 50.0),
        size: 60.0,
        radius: 10.0,
        alpha: 1.0,
        shadow_opacity: 0.5,
        pin_size: 15.0,
    };
    frame.flying_cover = Some(flying);
    ui.surface.fill(0);
    super::playback::thumbnail(
        &mut ui,
        &frame,
        (&view.playback.artwork, false),
        (315.0, 82.5),
    );
    assert!(ui.surface.pixels().all(|p| p.0 == [0; 4]));
    let bounds = CoverBounds {
        center: (f64::from(WIDTH) * 0.5 - 40.0, 50.0),
        half: 30.0,
        radius: 10.0,
        axes: (1.0, 1.0),
    };
    CoverPainter::bind(&mut ui).flying_cover_shadow(bounds, 0.5);
    assert!(ui.surface.get_pixel(452, 82)[3] > 0);
    ui.surface.fill(0);
    CoverPainter::bind(&mut ui).draw_flying_cover(
        flying,
        (0.0, frame.pin, frame.transport.pin_scale),
        view.playback.artwork.current.as_ref(),
    );
    let surface = &ui.surface;
    let pin = (70..90).flat_map(|y| (474..492).map(move |x| surface.get_pixel(x, y)[1]));
    assert!(pin.max().unwrap_or(0) > 150);
    Ok(())
}

#[test]
fn compact_cover_hides_when_flagged_and_draws_glass_rim() -> super::super::Result<()> {
    let cover = RgbaImage::from_pixel(32, 32, Rgba([200, 40, 40, 255]));
    let mut view = compact_music_view(false, "Compact Pose")?;
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let mut ui = Renderer::new(96, false)?;
    let mut frame = view.frame(1000.0);
    let bounds = CoverBounds {
        center: (400.0, 20.0),
        half: 11.0,
        radius: 6.0,
        axes: (1.0, 1.0),
    };
    frame.music = Some(crate::compact_music::Pose {
        alpha: 1.0,
        cover_alpha: 1.0,
        cover_scale: 1.0,
        axes: (1.0, 1.0),
        hide_cover: true,
    });
    ui.surface.fill(0);
    CoverPainter::bind(&mut ui).compact_cover(
        &frame,
        (&view.playback.artwork, view.settings.enable_blur_effects),
        (bounds, 0.0),
    );
    assert!(ui.surface.pixels().all(|p| p.0 == [0; 4]));
    CoverPainter::bind(&mut ui).cover_rim(bounds, (1.0, 1.0));
    assert!(ui.surface.get_pixel(400, 9)[3] > 0);
    Ok(())
}

#[test]
fn media_content_width_tracks_live_width_only_when_settled() -> super::super::Result<()> {
    let mut view = compact_music_view(false, "Width Tween")?;
    view.toggle(0.0);
    let morph = view.frame(100.0);
    assert!(view.running());
    assert!((media_content_width(&morph, &view) - morph.expanded_width()).abs() < 1e-6);
    let mut settled = view.frame(1000.0);
    assert!(!view.running());
    settled.width = 412.0;
    assert!((media_content_width(&settled, &view) - 412.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn volume_cover_blur_ramps_smoothly_without_threshold_jump() -> super::super::Result<()> {
    let mut view = compact_music_view(false, "Smooth Blur")?;
    let frame = view.frame(1000.0);
    let sample = |blur| {
        let mut f = frame;
        f.volume = Some(crate::volume::Pose {
            media_blur: blur,
            ..Default::default()
        });
        volume_cover_blur(&f, 0.8, true)
    };
    assert!(sample(0.2) < sample(0.35) && sample(0.35) < sample(0.36));
    Ok(())
}

#[test]
fn volume_media_blur_only_blurs_compact_cover() -> super::super::Result<()> {
    let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
    let mut view = compact_music_view(false, "Only Cover")?;
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let mut ui = Renderer::new(96, false)?;
    let mut frame = view.frame(1000.0);
    frame.pin = 1.0;
    frame.volume = Some(crate::volume::Pose {
        alpha: 0.5,
        visualizer_alpha: 0.9,
        media_blur: 0.0,
        ..Default::default()
    });
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    let sharp = ui.surface.clone();
    if let Some(vol) = &mut frame.volume {
        vol.media_blur = 6.0;
    }
    ui.surface.fill(0);
    super::playback::compact_music(&mut ui, &frame, 0.0, &view)?;
    let left = (f64::from(WIDTH) - frame.width) * 0.5;
    let bar_x = crate::canvas::pixel_bound(left + frame.width - 24.0);
    let bar_end = crate::canvas::pixel_bound(left + frame.width - 4.0);
    for y in 4..26 {
        for x in bar_x..bar_end {
            assert_eq!(ui.surface.get_pixel(x, y), sharp.get_pixel(x, y));
        }
    }
    assert_ne!(ui.surface, sharp);
    Ok(())
}

#[test]
fn cover_has_straight_edge_aa_at_unit_zoom_and_no_smear_when_shrunk() -> super::super::Result<()> {
    let image = RgbaImage::from_pixel(32, 32, Rgba([240, 240, 240, 255]));
    let mut ui = Renderer::new(96, false)?;
    let bounds = CoverBounds {
        center: (100.3, 100.0),
        half: 11.0,
        radius: 4.0,
        axes: (1.0, 1.0),
    };
    ui.surface.fill(0);
    CoverPainter::bind(&mut ui).cover(&image, bounds, (1.0, 1.0, 1.0));
    let aa_px = ui.surface.get_pixel(111, 100)[3];
    assert!(aa_px > 0 && aa_px < 255);
    let expanded = CoverBounds {
        center: (100.0, 100.0),
        half: 51.0,
        radius: 14.0,
        axes: (1.0, 1.0),
    };
    ui.surface.fill(0);
    CoverPainter::bind(&mut ui).cover(&image, expanded, (1.0, 1.0, 0.88));
    assert_eq!(ui.surface.get_pixel(149, 100)[3], 0);
    assert_eq!(ui.surface.get_pixel(100, 100)[3], 255);
    Ok(())
}

#[test]
fn pending_out_blur_works_without_backdrop_and_zoomed_lyrics_renders() -> super::super::Result<()> {
    let cover = checker_cover([240, 40, 40, 255], [10, 10, 10, 255]);
    let mut view = compact_music_view(false, "No Backdrop")?;
    view.playback.artwork.current = Some(cover);
    view.playback.artwork.start_pending_out_blur(1000.0, false);
    let pending = view.frame(1150.0);
    let mut ui = Renderer::new(96, false)?;
    let sharp = draw_with_blur(&mut ui, &mut view, &pending, false)?;
    let blurred = draw_with_blur(&mut ui, &mut view, &pending, true)?;
    assert_ne!(blurred, sharp);
    view.playback.lyrics.set_active_for_test(true);
    ui.surface.fill(0);
    LyricsPass::bind(&mut ui).draw_lyrics(
        (&view.playback, MediaPalette::default()),
        (252.0, 84.0),
        (0.96, 1.0),
    )?;
    Ok(())
}

fn settled_clock_renderer() -> super::super::Result<(MainView, Renderer)> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "clock".into();
    view.toggle(0.0);
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    Ok((view, ui))
}

fn draw_at(
    ui: &mut Renderer,
    view: &mut MainView,
    now: f64,
    time: &SYSTEMTIME,
) -> super::super::Result<()> {
    let frame = view.frame(now);
    ui.draw(&frame, time, view)
}

#[test]
fn hovered_clock_widget_leaves_no_rim_artifacts_and_animates_back_to_rest()
-> super::super::Result<()> {
    let (mut view, mut ui) = settled_clock_renderer()?;
    let t0 = SYSTEMTIME::default();
    let t1 = SYSTEMTIME { wSecond: 1, ..t0 };
    draw_at(&mut ui, &mut view, 1000.0, &t0)?;
    let rest = ui.surface.clone();
    assert!(ui.cache.previous.is_some());

    let widgets = crate::widgets::Widgets::get(&mut ui.widgets, 96)?;
    assert!(widgets.hover.set(true, "clock", (1000.0, false)));
    draw_at(&mut ui, &mut view, 1500.0, &t0)?;
    let hovered_t0 = ui.surface.clone();
    draw_at(&mut ui, &mut view, 2500.0, &t1)?;
    assert!(ui.cache.previous.is_none());

    let (_, mut fresh) = settled_clock_renderer()?;
    let fresh_w = crate::widgets::Widgets::get(&mut fresh.widgets, 96)?;
    assert!(fresh_w.hover.set(true, "clock", (1000.0, false)));
    draw_at(&mut fresh, &mut view, 2500.0, &t1)?;
    assert_eq!(ui.surface, fresh.surface);

    assert!(
        ui.widgets_mut()
            .unwrap()
            .hover
            .set(false, "clock", (2500.0, false))
    );
    draw_at(&mut ui, &mut view, 2600.0, &t0)?;
    assert!(ui.surface != hovered_t0 && ui.surface != rest && ui.cache.previous.is_none());
    draw_at(&mut ui, &mut view, 3000.0, &t0)?;
    assert!(ui.surface == rest && ui.cache.previous.is_some());
    Ok(())
}

#[test]
fn clear_outside_zeros_all_pixels_outside_shrunk_compact_shell() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let expanded = Frame {
        width: 920.0,
        height: 268.0,
        radius: 24.0,
        ..Frame::default()
    };
    ui.surface.fill(255);
    ShellPainter::bind(&mut ui).shell(&expanded, 0.0);
    let old = ui.cache.last_bounds.unwrap();
    assert!(old.right - old.left >= 920 && old.bottom >= 268);

    let compact = Frame {
        width: 220.0,
        height: 36.0,
        radius: 16.0,
        ..Frame::default()
    };
    ShellPainter::bind(&mut ui).shell(&compact, 0.0);
    let new = ui.cache.last_bounds.unwrap();
    assert!(new.right < old.right && new.bottom < old.bottom);
    for (x, y, px) in ui.surface.enumerate_pixels() {
        if x < new.left || x >= new.right || y >= new.bottom {
            assert_eq!(px.0, [0; 4], "stale pixel at ({x},{y})");
        }
    }
    Ok(())
}

#[test]
fn parallel_backdrop_mask_matches_scalar_row_paint_bit_for_bit() -> super::super::Result<()> {
    let bg = RgbaImage::from_fn(128, 128, |x, y| {
        Rgba([
            u8::try_from((x * 5 + y) % 256).unwrap_or(0),
            u8::try_from((y * 7) % 256).unwrap_or(0),
            200,
            255,
        ])
    });
    let mask = BackdropMask {
        rect: [40.0, 100.0, 320.0, 180.0],
        center: (0.30, 0.56),
        radius: 0.52,
        stops: [255.0, 153.0, 68.0],
    };
    let mut ui = Renderer::new(144, false)?;
    let layers = BackdropLayers {
        clip: Clip {
            left: 0,
            top: 0,
            right: ui.surface.width(),
            bottom: ui.surface.height(),
        },
        current: (&bg, 0.85, 1.1),
        outgoing: Some((&bg, 0.5, 1.0)),
        fade: 0.65,
        alpha: 0.9,
    };
    BackdropPainter::bind(&mut ui).backdrop_mask(&mask, &layers);
    let mut reference = RgbaImage::new(ui.surface.width(), ui.surface.height());
    let [x, mid, w, h] = mask.rect;
    let y = mid - h * 0.5;
    let clip = super::viewport::Viewport::from_renderer(&ui).clip(x, y, (w, h));
    let stride = reference.width() as usize;
    let ref_px = reference.as_mut().as_chunks_mut::<4>().0;
    for row in clip.top..clip.bottom {
        let sample_y = ((f64::from(row) + 0.5) / ui.scale - y) / h;
        let start = row as usize * stride;
        backdrop_row_paint(
            &mut ref_px[start + clip.left as usize..start + clip.right as usize],
            &ui.scratch.artwork_columns,
            &mask,
            (&layers, sample_y),
        );
    }
    assert_eq!(ui.surface, reference);
    assert!(ui.surface.pixels().any(|p| p.0[3] > 0));
    Ok(())
}

#[test]
fn blurred_cover_reuses_buffer_across_aspect_ratios_and_caps_blur_work() -> super::super::Result<()>
{
    let square = RgbaImage::from_fn(256, 256, |x, y| {
        Rgba([
            u8::try_from((x * 3) % 256).unwrap_or(0),
            u8::try_from((y * 5) % 256).unwrap_or(0),
            180,
            255,
        ])
    });
    let wide = RgbaImage::from_fn(256, 144, |x, y| {
        Rgba([
            180,
            u8::try_from((x * 7) % 256).unwrap_or(0),
            u8::try_from((y * 9) % 256).unwrap_or(0),
            255,
        ])
    });
    let mut ui = Renderer::new(144, false)?;
    let slot_sq = CoverPainter::bind(&mut ui)
        .ensure_blurred_cover(&square, 6.0, 22.0)
        .ok_or("missing compact blur")?;
    let dims_sq = ui.cache.blurred_covers[slot_sq]
        .as_ref()
        .ok_or("missing slot")?
        .image
        .dimensions();
    assert!(
        dims_sq.0 <= 64 && dims_sq.1 <= 64,
        "compact blur should downscale: {dims_sq:?}"
    );
    let slot_wide = CoverPainter::bind(&mut ui)
        .ensure_blurred_cover(&wide, 6.0, 102.0)
        .ok_or("missing wide blur")?;
    let cap_wide = ui.cache.blurred_covers[slot_wide]
        .as_ref()
        .ok_or("missing slot")?
        .image
        .as_raw()
        .capacity();
    let slot_next = CoverPainter::bind(&mut ui)
        .ensure_blurred_cover(&wide, 10.0, 102.0)
        .ok_or("missing next blur")?;
    let cap_next = ui.cache.blurred_covers[slot_next]
        .as_ref()
        .ok_or("missing slot")?
        .image
        .as_raw()
        .capacity();
    assert!(cap_next >= cap_wide && ui.scratch.blur_scratch.capacity() >= cap_next);
    Ok(())
}

#[test]
fn clear_outside_and_configure_never_touch_rows_below_dirty_bounds() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let compact = Frame {
        width: 220.0,
        height: 36.0,
        radius: 16.0,
        ..Frame::default()
    };
    ShellPainter::bind(&mut ui).shell(&compact, 0.0);
    let bounds = ui.cache.last_bounds.unwrap();
    assert!(bounds.bottom < ui.surface.height());

    let sentinel_row = ui.surface.height() - 1;
    let sentinel = image::Rgba([11, 22, 33, 44]);
    ui.surface.put_pixel(0, sentinel_row, sentinel);

    ui.configure(&vnotch_core::settings::NotchSettings::default());
    assert!(ui.cache.last_bounds.is_some());
    ShellPainter::bind(&mut ui).shell(&compact, 0.0);
    assert_eq!(ui.dirty.bottom, bounds.bottom);
    assert_eq!(ui.dirty.left, bounds.left);
    assert_eq!(ui.dirty.right, bounds.right);
    assert_eq!(*ui.surface.get_pixel(0, sentinel_row), sentinel);
    Ok(())
}

#[test]
fn settled_compact_draw_releases_offscreen_views_and_scratch() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.set_reduced(true);
    view.navigate(NotchView::Secondary, 100.0);
    ui.draw(&view.frame(100.0), &SYSTEMTIME::default(), &view)?;
    view.navigate(NotchView::Timer, 200.0);
    ui.draw(&view.frame(200.0), &SYSTEMTIME::default(), &view)?;
    assert!(ui.tray.is_some() && ui.panels.timer.is_some());

    ui.scratch.panel_scratch = RgbaImage::new(64, 64);
    ui.scratch.patch_scratch = RgbaImage::new(64, 64);
    ui.scratch.blur_scratch = vec![1; 1024];
    ui.scratch.mask_scratch = vec![2; 1024];
    ui.scratch.sample_columns = vec![[0; 4]; 64];
    ui.scratch.artwork_columns = vec![(0.0, None); 64];
    ui.scratch.scaled_columns = vec![None; 64];
    ui.cache.dial.raw = vec![[0; 4]; 64];
    ui.cache.text_strip.raw = vec![[0; 4]; 64];

    view.navigate(NotchView::Compact, 300.0);
    ui.draw(&view.frame(300.0), &SYSTEMTIME::default(), &view)?;
    assert!(
        ui.tray.is_none()
            && ui.panels.timer.is_none()
            && ui.panels.camera.is_none()
            && ui.panels.usage.is_none()
            && ui.panels.mixer.is_none()
            && ui.lyrics.is_none()
            && ui.volume.is_none()
            && ui.cache.privacy_base.is_none()
            && ui.notices.notice().is_none()
            && !ui.notices.has_quota()
            && ui.notices.device().is_none()
            && ui.notices.charge().is_none()
    );
    assert_eq!(
        ui.scratch.panel_scratch.as_raw().capacity()
            + ui.scratch.patch_scratch.as_raw().capacity()
            + ui.scratch.blur_scratch.capacity()
            + ui.scratch.mask_scratch.capacity()
            + ui.scratch.sample_columns.capacity()
            + ui.scratch.artwork_columns.capacity()
            + ui.scratch.scaled_columns.capacity()
            + ui.cache.dial.raw.capacity()
            + ui.cache.text_strip.raw.capacity(),
        0
    );
    Ok(())
}

#[test]
fn settled_compact_hover_allows_spectrum_fast_path_in_notch_mode() -> super::super::Result<()> {
    let mut view = compact_music_view(false, "Short")?;
    view.settings.corner_radius = 16;
    view.settings.enable_notch_border = false;
    view.load_settings(&view.settings.clone_clean());
    let cover = checker_cover([240, 40, 40, 255], [20, 20, 20, 255]);
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let _ = view.frame(0.0);
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    view.music.set_thumbnail_hovered(true, 1000.0);
    let settled = view.frame(1600.0);
    assert!(settled.compact_hover.active());
    ui.draw(&settled, &SYSTEMTIME::default(), &view)?;
    assert!(ui.cache.spectrum.is_some());
    assert!(SpectrumLayer::bind(&mut ui).redraw(
        &view.frame(1620.0),
        &view.music,
        &view.playback.artwork
    )?);
    Ok(())
}

#[test]
fn play_pause_renders_distinct_play_and_pause_glyphs_with_default_shadow()
-> super::super::Result<()> {
    let mut paused_ui = Renderer::new(96, false)?;
    let bg = Rgba([160, 140, 40, 0]);
    for px in paused_ui.surface.pixels_mut() {
        *px = bg;
    }
    TilePainter::bind(&mut paused_ui).draw_play_pause(
        (100.0, 100.0),
        (1.0, [255; 3], true),
        (1.0, 0.0),
    );
    let play_center = paused_ui.surface.get_pixel(100, 100).0;
    let play_top_left = paused_ui.surface.get_pixel(96, 95).0;
    let play_top_right = paused_ui.surface.get_pixel(104, 95).0;
    let play_shadow = paused_ui.surface.get_pixel(100, 109).0;
    assert!(play_center[0] > 230 && play_center[3] == 0);
    assert!(play_top_left[0] > 230 && play_top_right[0] < 180);
    assert!(play_shadow[0] < bg[0] && play_shadow[3] == 0);

    let mut playing_ui = Renderer::new(96, false)?;
    for px in playing_ui.surface.pixels_mut() {
        *px = bg;
    }
    TilePainter::bind(&mut playing_ui).draw_play_pause(
        (100.0, 100.0),
        (1.0, [255; 3], true),
        (1.0, 1.0),
    );
    let pause_center = playing_ui.surface.get_pixel(100, 100).0;
    let pause_left = playing_ui.surface.get_pixel(96, 100).0;
    let pause_right = playing_ui.surface.get_pixel(104, 100).0;
    let pause_shadow = playing_ui.surface.get_pixel(96, 109).0;
    assert!(pause_center[0] < bg[0] && pause_center[3] == 0);
    assert!(pause_left[0] > 230 && pause_right[0] > 230);
    assert!(pause_shadow[0] < bg[0] && pause_shadow[3] == 0);
    assert_ne!(paused_ui.surface, playing_ui.surface);
    Ok(())
}

#[test]
fn widget_day_renders_full_bright_matching_month_header() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    ui.surface.fill(0);
    CalendarPass::bind(&mut ui).draw_widget_day((60.0, 60.0), (1.0, 1.0), 27)?;
    let peak = (40..80_u32)
        .flat_map(|y| (40..80_u32).map(move |x| (x, y)))
        .map(|(x, y)| ui.surface.get_pixel(x, y).0[0])
        .max()
        .unwrap_or(0);
    assert!(peak >= 245, "widget day peak brightness {peak} is too dim");
    Ok(())
}

#[test]
fn oversized_greeting_is_hidden_on_both_clock_widgets() -> crate::Result<()> {
    let mut font = Font::new(144)?;
    let text = "This greeting is too long for the available widget width";
    let mut image = RgbaImage::new(240, 60);
    let mut canvas = crate::canvas::Canvas {
        font: &mut font,
        target: crate::canvas::Target {
            image: &mut image,
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 240,
                bottom: 60,
            },
            origin: (0.0, 0.0),
            scale: 1.5,
            opacity: 1.0,
        },
    };
    super::fonts::RenderFonts::draw_calendar_greeting(&mut canvas, text, (50.0, 138.0, 10.0), 1.0)?;
    super::fonts::RenderFonts::draw_digital_greeting(&mut canvas, text, (90.0, 138.0, 30.0), 1.0)?;
    assert_eq!(region_peak(&image, 0..240, 0..60), 0);
    Ok(())
}

#[test]
fn vietnamese_digital_clock_separates_month_and_shows_full_greeting() -> super::super::Result<()> {
    for dpi in [96_u32, 120] {
        let scale = f64::from(dpi) / 96.0;
        let mut renderer = Renderer::new(dpi, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.language = "vi".into();
        view.settings.expanded_widget = "digitalclock".into();
        view.settings.enable_hello_greeting = true;
        view.toggle(0.0);
        let frame = view.frame(1500.0);
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 27,
            wHour: 16,
            wMinute: 21,
            ..Default::default()
        };
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        assert!(
            renderer.calendar.month_width > 40.0,
            "expected wide Vietnamese month width at {dpi} DPI, got {}",
            renderer.calendar.month_width
        );
        let left = (f64::from(WIDTH) - media_content_width(&frame, &view)) / 2.0 + frame.media_x;
        let base_y = super::viewport::Viewport::from_renderer(&renderer).shell_top(&frame)
            + frame.content_y
            + frame.widget_y
            + 80.5;
        let gap_start = crate::canvas::pixel_bound(
            ((left + 325.0 + renderer.calendar.month_width + 1.0) * scale).floor(),
        );
        let gap_end = crate::canvas::pixel_bound(
            ((left + 325.0 + renderer.calendar.month_width + 5.0) * scale).ceil(),
        );
        let y0 = crate::canvas::pixel_bound(((base_y - 16.0) * scale).floor());
        let y1 = crate::canvas::pixel_bound(((base_y - 4.0) * scale).ceil());
        let clean_col = (gap_start..=gap_end)
            .any(|col| (y0..=y1).all(|row| renderer.surface.get_pixel(col, row).0[0] < 16));
        assert!(
            clean_col,
            "month label overlapped digital clock at {dpi} DPI (month_width={})",
            renderer.calendar.month_width
        );

        let greeting = renderer.locale.get("greeting.enjoyDay");
        let mut font = Font::new(dpi)?;
        let adv = font.label(&greeting, 10.0)?.advance / scale;
        assert!(
            adv > 94.0 && adv <= 136.0,
            "unexpected vi greeting width {adv}"
        );
        let greet_x0 = crate::canvas::pixel_bound(((left + 322.0) * scale).floor());
        let greet_x1 = crate::canvas::pixel_bound(((left + 360.0) * scale).ceil());
        let gy0 = crate::canvas::pixel_bound(((base_y + 27.0) * scale).floor());
        let gy1 = crate::canvas::pixel_bound(((base_y + 39.0) * scale).ceil());
        let left_ink = (gy0..=gy1)
            .flat_map(|row| (greet_x0..=greet_x1).map(move |col| (col, row)))
            .any(|(col, row)| renderer.surface.get_pixel(col, row).0[0] > 40);
        assert!(
            left_ink,
            "expected full Vietnamese greeting to extend cleanly into left column at {dpi} DPI"
        );
    }
    Ok(())
}

#[test]
fn vietnamese_calendar_shows_spaced_month_and_full_greeting() -> super::super::Result<()> {
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 27,
        wHour: 19,
        wMinute: 26,
        ..Default::default()
    };
    for dpi in [96_u32, 120, 144] {
        let scale = f64::from(dpi) / 96.0;
        let mut renderer = Renderer::new(dpi, false)?;
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.language = "vi".into();
        view.settings.expanded_widget = "calendar".into();
        view.settings.enable_hello_greeting = true;
        view.toggle(0.0);
        let frame = view.frame(1500.0);
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        let left = (f64::from(WIDTH) - media_content_width(&frame, &view)) / 2.0 + frame.media_x;
        let base_y = super::viewport::Viewport::from_renderer(&renderer).shell_top(&frame)
            + frame.content_y
            + frame.widget_y
            + 80.5;
        let x0 = crate::canvas::pixel_bound(((left + 322.0) * scale).floor());
        let x1 = crate::canvas::pixel_bound(((left + 360.0) * scale).ceil());
        let y0 = crate::canvas::pixel_bound(((base_y + 27.0) * scale).floor());
        let y1 = crate::canvas::pixel_bound(((base_y + 39.0) * scale).ceil());
        let left_ink = (y0..=y1)
            .flat_map(|r| (x0..=x1).map(move |c| (c, r)))
            .any(|(c, r)| renderer.surface.get_pixel(c, r).0[0] > 40);
        assert!(left_ink, "calendar vi greeting truncated at {dpi} DPI");
    }
    let mut renderer = Renderer::new(144, false)?;
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings.language = "vi".into();
    view.settings.expanded_widget = "wordclock".into();
    view.toggle(0.0);
    renderer.configure(&view.settings);
    renderer.draw(&view.frame(1500.0), &time, &view)?;
    Ok(())
}

#[test]
fn hovered_progress_bar_head_has_no_outside_bleed_or_ghost_cap() -> super::super::Result<()> {
    let mut ui = Renderer::new(96, false)?;
    let bg = Rgba([20, 16, 12, 0]);
    for px in ui.surface.pixels_mut() {
        *px = bg;
    }
    let mut pose = crate::media::TransportPose::default();
    pose.seek_hover = 1.0;
    pose.seek_active = true;
    pose.palette = MediaPalette::from_tint(Some([215, 117, 72]));
    TransportPainter::bind(&mut ui).progress_bar((100.0, 80.0), (1.0, 0.5), &pose);
    let head_x = 190_u32;
    assert_eq!(ui.surface.get_pixel(head_x, 72).0, bg.0);
    assert_eq!(ui.surface.get_pixel(head_x, 88).0, bg.0);
    assert_eq!(ui.surface.get_pixel(head_x + 3, 80).0, [38, 38, 38, 0]);
    Ok(())
}

#[test]
fn glass_shell_exterior_shadow_fast_path_matches_scalar_bit_for_bit() -> super::super::Result<()> {
    for dpi in [96_u32, 120, 144] {
        for glow_level in [0.0_f64, 0.15, 0.35] {
            let mut view = MainView::new(crate::Layout {
                island: false,
                widget: true,
            })?;
            view.settings.notch_style = "liquidglass".into();
            view.toggle(0.0);
            let mut frame = view.frame(1200.0);
            frame.glow = glow_level;
            let mut ui = Renderer::new(dpi, false)?;
            ui.configure(&view.settings);
            let ui_w = ui.surface.width() as usize;
            for (y, row) in ui
                .surface
                .as_mut()
                .as_chunks_mut::<4>()
                .0
                .chunks_exact_mut(ui_w)
                .enumerate()
            {
                for (x, px) in row.iter_mut().enumerate() {
                    *px = match (x + y) % 4 {
                        0 => [0, 0, 0, 0],
                        1 => [
                            u8::try_from((x * 7 + y) % 256).unwrap_or(0),
                            u8::try_from((x * 3 + y * 5) % 256).unwrap_or(0),
                            u8::try_from((x * 11 + y * 2) % 256).unwrap_or(0),
                            255,
                        ],
                        2 => {
                            let a = u8::try_from((x * 5 + y * 13) % 255).unwrap_or(0);
                            [a.min(180), a.min(90), a.min(220), a]
                        }
                        _ => [
                            u8::try_from((x * 17) % 256).unwrap_or(0),
                            u8::try_from((y * 19) % 256).unwrap_or(0),
                            85,
                            255,
                        ],
                    };
                }
            }
            let (power, spread, shadow) = (3.2, 24.0, 0.55);
            let top = super::viewport::Viewport::from_renderer(&ui).shell_top(&frame);
            let scale = ui.scale;
            let center = f64::from(WIDTH) * 0.5;
            let extent = frame.width * 0.5 + spread + 2.0;
            let columns = super::viewport::Viewport::from_renderer(&ui)
                .columns(center - extent, center + extent);
            let rows = super::viewport::Viewport::from_renderer(&ui)
                .rows(0.0, top + frame.height + spread + 4.0);
            let mut reference = ui.surface.clone();
            ShellPainter::bind(&mut ui).glass_shell(&frame, top, (power, spread, shadow));

            let island_t = super::viewport::Viewport::from_renderer(&ui).island_t(&frame);
            let profile = GlassShadow {
                frame: &frame,
                island_t,
                power,
                scale,
                strength: shadow,
                normalization: 20.0 / spread.max(1.0),
            };
            let stride = reference.width() as usize;
            let (pixels, _) = reference.as_mut().as_chunks_mut::<4>();
            let (active_rows, below) = pixels.split_at_mut(rows.end as usize * stride);
            below.fill([0, 0, 0, 0]);
            for row_px in active_rows.chunks_exact_mut(stride) {
                row_px[..columns.start as usize].fill([0, 0, 0, 0]);
                row_px[columns.end as usize..].fill([0, 0, 0, 0]);
            }
            for row in rows {
                let y = (f64::from(row) + 0.5) / scale - top;
                let shade = ShadowRow::glass(y, &frame, island_t, profile.normalization);
                let line = &mut active_rows[row as usize * stride..];
                for col in columns.clone() {
                    let x = (f64::from(col) + 0.5) / scale - center;
                    profile.composite_pixel(
                        image::Pixel::from_slice_mut(&mut line[col as usize]),
                        Some(&shade),
                        (x, y),
                    );
                }
            }
            for y in 0..ui.surface.height() {
                for x in 0..ui.surface.width() {
                    let got = ui.surface.get_pixel(x, y).0;
                    let exp = reference.get_pixel(x, y).0;
                    assert_eq!(
                        got, exp,
                        "glass_shell mismatch at dpi={dpi} glow={glow_level} ({x},{y})"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Test fixed-point shadow weights fit in u32/u8"
)]
fn content_shadow_row_bounds_and_fast_compose_match_scalar_bit_for_bit() -> super::super::Result<()>
{
    for (scale, shadow_alpha) in [(1.0_f64, 1.0_f64), (1.25, 0.65), (1.5, 0.0)] {
        let mut layer = RgbaImage::new(96, 80);
        for y in 26..42 {
            for x in 18..64 {
                let px = match (x + y) % 4 {
                    0 => [255, 180, 90, 255],
                    1 => [80, 120, 40, 140],
                    2 => [160, 0, 0, 0],
                    _ => [0, 0, 0, 0],
                };
                layer.put_pixel(x, y, Rgba(px));
            }
        }
        let clip = Clip {
            left: 6,
            top: 4,
            right: 90,
            bottom: 76,
        };
        let mut fast = ContentShadow::default();
        fast.capture(&layer, clip, scale)?;

        let (clip_w, clip_h) = (clip.right - clip.left, clip.bottom - clip.top);
        let mut ref_ink = Vec::with_capacity((clip_w * clip_h) as usize);
        let mut ref_blur = Vec::with_capacity((clip_w * clip_h) as usize);
        for y in clip.top..clip.bottom {
            for x in clip.left..clip.right {
                let [r, g, b, a] = layer.get_pixel(x, y).0;
                let alpha = a.max(r).max(g).max(b);
                ref_ink.push([r, g, b, alpha]);
                ref_blur.push(alpha);
            }
        }
        let mut scratch = Vec::new();
        blur_shadow(&mut ref_blur, &mut scratch, (clip_w, clip_h), 8.0 * scale)?;
        assert_eq!(fast.blurred, ref_blur, "blur mismatch at scale={scale}");

        let mut dst_fast = RgbaImage::from_fn(96, 80, |x, y| {
            Rgba([
                u8::try_from((x * 7 + y * 3) % 256).unwrap_or(0),
                u8::try_from((x * 5 + y * 11) % 256).unwrap_or(0),
                u8::try_from((x * 13 + y * 2) % 256).unwrap_or(0),
                if (x + y) % 3 == 0 { 255 } else { 190 },
            ])
        });
        let mut dst_ref = dst_fast.clone();
        fast.compose(&mut dst_fast, clip, (scale, shadow_alpha));

        let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
            .max(0)
            .cast_unsigned();
        let offset = depth as usize * clip_w as usize;
        let shade_q16 = (shadow_alpha.clamp(0.0, 1.0) * (65_536.0 / 510.0)).round() as u32;
        for y in clip.top..clip.bottom {
            for x in clip.left..clip.right {
                let idx = (y - clip.top) as usize * clip_w as usize + (x - clip.left) as usize;
                let ink = ref_ink[idx];
                let shade = if idx >= offset {
                    ref_blur[idx - offset]
                } else {
                    0
                };
                if ink[3] > 0 || shade > 0 {
                    let px = dst_ref.get_pixel_mut(x, y);
                    let ink_keep_q16 = (u64::from(255 - ink[3]) * 65_793 + 128) >> 8;
                    let inv_shade = 65_536_u32.saturating_sub(u32::from(shade) * shade_q16);
                    let keep_q16 = ((ink_keep_q16 * u64::from(inv_shade) + 32_768) >> 16) as u32;
                    for c in 0..3 {
                        px[c] = (((u32::from(px[c]) * keep_q16 + 32_768) >> 16) as u8)
                            .saturating_add(ink[c]);
                    }
                    px[3] = 255 - (((u32::from(255 - px[3]) * keep_q16 + 32_768) >> 16) as u8);
                }
            }
        }
        assert_eq!(
            dst_fast, dst_ref,
            "compose mismatch at scale={scale} shadow_alpha={shadow_alpha}"
        );
    }
    let mut wide_layer = RgbaImage::new(20, 8);
    for x in 0..10 {
        wide_layer.put_pixel(x, 1, Rgba([255, 255, 255, 255]));
    }
    let wide_clip = Clip {
        left: 0,
        top: 0,
        right: 20,
        bottom: 4,
    };
    let mut resized = ContentShadow::default();
    resized.capture(&wide_layer, wide_clip, 1.0)?;
    assert!(!resized.row_has_ink[2]);
    let mut narrow_layer = RgbaImage::new(20, 8);
    for x in 0..10 {
        narrow_layer.put_pixel(x, 2, Rgba([255, 255, 255, 255]));
    }
    let narrow_clip = Clip {
        left: 0,
        top: 0,
        right: 10,
        bottom: 8,
    };
    resized.capture(&narrow_layer, narrow_clip, 1.0)?;
    assert!(resized.row_has_ink[2]);
    let mut fresh = ContentShadow::default();
    fresh.capture(&narrow_layer, narrow_clip, 1.0)?;
    assert_eq!(resized.blurred, fresh.blurred);
    assert_eq!(resized.active_rows, fresh.active_rows);
    let mut out_resized = RgbaImage::from_pixel(20, 8, Rgba([40, 60, 80, 255]));
    let mut out_fresh = out_resized.clone();
    resized.compose(&mut out_resized, narrow_clip, (1.0, 1.0));
    fresh.compose(&mut out_fresh, narrow_clip, (1.0, 1.0));
    assert_eq!(out_resized, out_fresh);
    Ok(())
}

#[test]
fn idle_compact_draw_trims_oversized_panel_and_blur_scratch() -> super::super::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let mut ui = Renderer::new(96, false)?;
    ui.scratch.panel_scratch = RgbaImage::new(WIDTH, HEIGHT);
    ui.scratch.blur_scratch = vec![0; 128 * 1024];
    ui.scratch.mask_scratch = vec![0; 128 * 1024];
    let frame = view.frame(0.0);
    ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
    assert_eq!(ui.scratch.panel_scratch.dimensions(), (0, 0));
    assert_eq!(ui.scratch.panel_scratch.as_raw().capacity(), 0);
    assert_eq!(ui.scratch.blur_scratch.capacity(), 0);
    assert_eq!(ui.scratch.mask_scratch.capacity(), 0);
    Ok(())
}
