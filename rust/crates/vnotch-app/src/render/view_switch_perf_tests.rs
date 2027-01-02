use super::shell::ShellPainter;
use super::{Renderer, WIDTH};
use crate::motion::{Frame, MainView};
use image::{Rgba, RgbaImage};
use vnotch_core::platform::NotchView;
use vnotch_core::power::TICKS_PER_SECOND;

use std::io::Write;
use std::time::Instant;
use vnotch_core::settings::{LiquidGlassConfig, NotchSettings};
use windows_sys::Win32::Foundation::SYSTEMTIME;

fn make_glass_request(
    frame: &Frame,
    config: &LiquidGlassConfig,
    scale: f64,
) -> super::super::Result<crate::glass::worker::Request> {
    let plan = crate::glass::Plan::new(
        frame,
        config,
        crate::glass::Placement {
            scale,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        },
    )?;
    Ok(crate::glass::worker::Request {
        plan,
        config: config.clone(),
        interval_ms: 1000.0 / 60.0,
        expansion: 0.0,
        input: crate::glass::interaction::LensInput::SHADER_DEFAULTS,
        invisible_mode: false,
    })
}

#[test]
fn explicit_liquid_glass_draws_media_when_windows_transparency_is_off() -> crate::Result<()> {
    let mut view = make_test_view(false)?;
    let mut ui = Renderer::new(96, false)?;
    ui.style.glass_access = crate::glass::GlassAccess::Opaque;
    ui.configure(&view.settings);
    assert!(!ui.live_glass());

    view.settings.notch_style = "liquidglass".into();
    view.settings.liquid_glass.use_gpu_refraction = true;
    ui.configure(&view.settings);
    assert!(ui.live_glass());
    view.navigate(NotchView::Media, 0.);
    let frame = view.frame(1000.);
    assert_eq!(frame.page, NotchView::Media);
    let req = make_glass_request(&frame, &view.settings.liquid_glass, ui.scale)?;
    let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &req.config, true)?;
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 27,
        ..Default::default()
    };
    ui.draw(&frame, &time, &view)?;
    let fallback = ui.surface.clone();
    ui.set_glass(Some(plate));
    ui.draw(&frame, &time, &view)?;
    let center = WIDTH / 2;
    let row = crate::canvas::pixel_bound(frame.height - 5.);
    assert_ne!(
        ui.surface.get_pixel(center, row),
        fallback.get_pixel(center, row)
    );

    view.settings.notch_style = "default".into();
    ui.configure(&view.settings);
    assert!(!ui.live_glass());
    assert!(ui.glass.is_none());
    Ok(())
}

#[test]
fn glass_access_rejects_late_capture_and_draws_a_contrast_border() -> crate::Result<()> {
    let mut view = make_test_view(true)?;
    let frame = view.frame(0.0);
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    let req = make_glass_request(&frame, &view.settings.liquid_glass, ui.scale)?;
    let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &req.config, true)?;
    let fill = crate::canvas::HISTORY_SURFACE;
    ui.style.glass_access = crate::glass::GlassAccess::Contrast {
        fill,
        ink: crate::canvas::WHITE,
    };
    assert!(!ui.live_glass());
    ui.set_glass(Some(plate));
    assert!(ui.glass.is_none());
    ShellPainter::bind(&mut ui).paint_glass_backdrop(&frame, 0.0, None);
    assert_eq!(ui.surface.get_pixel(WIDTH / 2, 0).0, [255; 4]);
    assert_eq!(&ui.surface.get_pixel(WIDTH / 2, 10).0[..3], &fill);
    Ok(())
}

#[test]
fn spotlight_handoff_keeps_the_glass_pixels_when_fading_content() -> crate::Result<()> {
    let mut view = make_test_view(true)?;
    let mut ui = Renderer::new(96, false)?;
    ui.style.glass_access = crate::glass::GlassAccess::Live;
    let mut frame = Frame {
        width: 200.,
        height: 32.,
        radius: 14.,
        ..Default::default()
    };
    let req = make_glass_request(&frame, &view.settings.liquid_glass, ui.scale)?;
    let time = SYSTEMTIME::default();
    for shadow in [false, true] {
        view.settings.enable_shadow = shadow;
        ui.configure(&view.settings);
        ui.set_glass(Some(crate::glass::Plate::synthetic_for_test(
            &req.plan,
            &req.config,
            true,
        )?));
        frame.handoff = None;
        ui.draw(&frame, &time, &view)?;
        let center = *ui.surface.get_pixel(WIDTH / 2, 16);
        assert_ne!(center[0], 0);
        frame.handoff = Some((0.3, 14.));
        ui.draw(&frame, &time, &view)?;
        assert_eq!(*ui.surface.get_pixel(WIDTH / 2, 16), center);
    }
    Ok(())
}

#[test]
fn glass_fallback_is_only_opaque_while_waiting_for_capture() -> crate::Result<()> {
    let mut view = make_test_view(true)?;
    view.settings.liquid_glass.opacity = 0.0;
    let frame = view.frame(0.0);
    let mut ui = Renderer::new(96, false)?;
    ui.configure(&view.settings);
    let center = (WIDTH / 2, crate::canvas::pixel_bound(frame.height * 0.5));
    let alpha = |ui: &Renderer| ui.surface.get_pixel(center.0, center.1)[3];
    ShellPainter::bind(&mut ui).paint_glass_backdrop(&frame, 0.0, None);
    assert_eq!(alpha(&ui), 255);
    let req = make_glass_request(&frame, &view.settings.liquid_glass, ui.scale)?;
    let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &req.config, true)?;
    ui.set_glass(Some(plate));
    ShellPainter::bind(&mut ui).paint_glass_backdrop(&frame, 0.0, None);
    assert!(alpha(&ui) < 255);
    ui.set_glass(None);
    ShellPainter::bind(&mut ui).paint_glass_backdrop(&frame, 0.0, None);
    assert_eq!(alpha(&ui), 255);
    assert_eq!(ui.surface.get_pixel(0, 0)[3], 0);
    Ok(())
}

fn make_test_view(glass: bool) -> super::super::Result<MainView> {
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    view.settings = NotchSettings {
        language: "vi".into(),
        expanded_widget: "digitalclock".into(),
        notch_style: if glass {
            "liquidglass".into()
        } else {
            "default".into()
        },
        enable_blur_effects: true,
        ai_usage_show_codex: true,
        ..Default::default()
    };
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Thái Đinh - Những Ngày Vắng Em".into(),
        artist: "Thái Đinh".into(),
        is_playing: true,
        position_ticks: 92 * TICKS_PER_SECOND,
        duration_ticks: 250 * TICKS_PER_SECOND,
        ..Default::default()
    });
    view.camera.failed = true;
    Ok(view)
}

fn make_renderer(view: &mut MainView, glass: bool) -> super::super::Result<Renderer> {
    let mut renderer = Renderer::new(144, false)?;
    renderer.configure(&view.settings);
    if glass {
        let mut config = view.settings.liquid_glass.clone();
        config.use_gpu_refraction = true;
        let base = view.frame(0.0);
        let req = make_glass_request(&base, &config, renderer.scale)?;
        let plate = crate::glass::Plate::synthetic_for_test(&req.plan, &config, true)?;
        renderer.set_glass(Some(plate));
    }
    Ok(renderer)
}

fn time_transition(
    label: &str,
    from_tab: Option<NotchView>,
    to_tab: NotchView,
    glass: bool,
) -> super::super::Result<()> {
    let mut view = make_test_view(glass)?;
    let mut renderer = make_renderer(&mut view, glass)?;
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 27,
        wHour: 16,
        wMinute: 21,
        wSecond: 30,
        ..Default::default()
    };
    if let Some(start) = from_tab {
        view.navigate(start, 0.0);
        let settled = view.frame(1000.0);
        renderer.draw(&settled, &time, &view)?;
    } else {
        let settled = view.frame(0.0);
        renderer.draw(&settled, &time, &view)?;
    }
    let t0 = 1200.0;
    if to_tab == NotchView::Compact {
        view.navigate(NotchView::Compact, t0);
    } else if from_tab.is_none() {
        view.navigate(to_tab, t0);
    } else {
        view.navigate_tab(to_tab, t0);
    }
    let mut config = view.settings.liquid_glass.clone();
    config.use_gpu_refraction = true;
    let frames = 30_usize;
    let mut total_draw_ms = 0.0_f64;
    let mut max_draw_ms = 0.0_f64;
    let mut total_align_ms = 0.0_f64;
    for i in 0..frames {
        let now = t0 + 10.0 + f64::from(u32::try_from(i)?) * 8.0;
        let frame = view.frame(now);
        if glass {
            let req = make_glass_request(&frame, &config, renderer.scale)?;
            let a0 = Instant::now();
            renderer.align_glass(&req);
            total_align_ms += a0.elapsed().as_secs_f64() * 1000.0;
        }
        let d0 = Instant::now();
        renderer.draw(&frame, &time, &view)?;
        let dt = d0.elapsed().as_secs_f64() * 1000.0;
        total_draw_ms += dt;
        if dt > max_draw_ms {
            max_draw_ms = dt;
        }
    }
    let avg_draw = total_draw_ms / frames as f64;
    let avg_align = total_align_ms / frames as f64;
    let skin = if glass { "glass" } else { "plain" };
    let _ = writeln!(
        std::io::stderr(),
        "[perf] {skin:5} {label:22} avg_draw={avg_draw:6.2}ms max_draw={max_draw_ms:6.2}ms avg_align={avg_align:6.2}ms total={:6.2}ms",
        avg_draw + avg_align
    );
    Ok(())
}

fn measure_samples(label: &str, dpi: u32, samples: &mut [f64]) {
    samples.sort_by(f64::total_cmp);
    let p50 = samples[samples.len() / 2];
    let p99 = samples[(samples.len() * 99) / 100];
    let max = samples.last().copied().unwrap_or(0.0);
    let _ = writeln!(
        std::io::stderr(),
        "[latency] dpi={dpi:3} {label:32} p50={p50:5.2}ms p99={p99:5.2}ms max={max:5.2}ms"
    );
}

fn make_256_cover(phase: u32) -> RgbaImage {
    RgbaImage::from_fn(256, 256, |x, y| {
        let c = ((x + phase) / 8 + y / 8) % 2;
        if c == 0 {
            Rgba([220, 70, 140, 255])
        } else {
            Rgba([30, 50, 190, 255])
        }
    })
}

fn probe_dpi_worst_case(dpi: u32, glass: bool) -> super::super::Result<()> {
    let mut view = make_test_view(glass)?;
    view.settings.show_media_art_background = true;
    view.tray.data = crate::compare::sample_cards();
    view.tray.width = 624.0;
    view.playback
        .artwork
        .load_with_backdrop(make_256_cover(0), 0.0)?;
    let mut ui = Renderer::new(dpi, false)?;
    ui.configure(&view.settings);
    let mut config = view.settings.liquid_glass.clone();
    config.use_gpu_refraction = true;
    if glass {
        let base = view.frame(0.0);
        let req = make_glass_request(&base, &config, ui.scale)?;
        ui.set_glass(Some(crate::glass::Plate::synthetic_for_test(
            &req.plan, &config, true,
        )?));
    }
    let time = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 27,
        wHour: 16,
        wMinute: 21,
        wSecond: 30,
        ..Default::default()
    };
    for tab in [
        NotchView::Media,
        NotchView::Secondary,
        NotchView::Timer,
        NotchView::AudioMixer,
        NotchView::Camera,
        NotchView::AiUsage,
        NotchView::Compact,
    ] {
        view.navigate(tab, 0.0);
        let frame = view.frame(1000.0);
        if glass {
            ui.align_glass(&make_glass_request(&frame, &config, ui.scale)?);
        }
        ui.draw(&frame, &time, &view)?;
    }
    let skin = if glass { "glass" } else { "plain" };
    probe_post_trim_expands(&mut ui, &mut view, (&time, &config, dpi, skin))?;
    probe_cover_blur_transition(&mut ui, &mut view, (&time, &config, dpi, skin))
}

fn probe_post_trim_expands(
    ui: &mut Renderer,
    view: &mut MainView,
    (time, config, dpi, skin): (&SYSTEMTIME, &LiquidGlassConfig, u32, &str),
) -> super::super::Result<()> {
    let mut all_ms = Vec::with_capacity(180);
    for tab in [
        NotchView::Media,
        NotchView::Secondary,
        NotchView::Timer,
        NotchView::AudioMixer,
        NotchView::Camera,
        NotchView::AiUsage,
    ] {
        view.navigate(NotchView::Compact, 0.0);
        let compact = view.frame(2000.0);
        ui.draw(&compact, time, view)?;
        view.navigate(tab, 2100.0);
        let mut samples = Vec::with_capacity(24);
        for step in 0..24_u32 {
            let frame = view.frame(2110.0 + f64::from(step) * 16.0);
            if ui.style.glass_enabled(ui.glass.as_ref()) {
                ui.align_glass(&make_glass_request(&frame, config, ui.scale)?);
            }
            let start = Instant::now();
            ui.draw(&frame, time, view)?;
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            samples.push(ms);
            all_ms.push(ms);
        }
        measure_samples(&format!("{skin} trim->expand {tab:?}"), dpi, &mut samples);
    }
    measure_samples(&format!("{skin} ALL trim->expand"), dpi, &mut all_ms);
    Ok(())
}

fn probe_cover_blur_transition(
    ui: &mut Renderer,
    view: &mut MainView,
    (time, config, dpi, skin): (&SYSTEMTIME, &LiquidGlassConfig, u32, &str),
) -> super::super::Result<()> {
    view.navigate(NotchView::Media, 0.0);
    let settled = view.frame(1000.0);
    ui.draw(&settled, time, view)?;
    view.playback.artwork.start_pending_out_blur(1100.0, false);
    view.playback
        .artwork
        .load_with_backdrop(make_256_cover(16), 1200.0)?;
    let mut samples = Vec::with_capacity(30);
    for step in 0..30_u32 {
        let frame = view.frame(1200.0 + f64::from(step) * 16.0);
        if ui.style.glass_enabled(ui.glass.as_ref()) {
            ui.align_glass(&make_glass_request(&frame, config, ui.scale)?);
        }
        let start = Instant::now();
        ui.draw(&frame, time, view)?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    measure_samples(&format!("{skin} cover blur 256x256"), dpi, &mut samples);
    Ok(())
}

#[test]
#[ignore = "Manual latency probe across all views and 96-192 DPI"]
fn worst_case_frame_latency_probe() -> super::super::Result<()> {
    for dpi in [96_u32, 120, 144, 192] {
        for glass in [false, true] {
            probe_dpi_worst_case(dpi, glass)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "Manual performance probe for view-switch latency"]
fn view_switch_perf_baseline() -> super::super::Result<()> {
    let cases: [(&str, Option<NotchView>, NotchView); 7] = [
        ("Compact -> Media", None, NotchView::Media),
        (
            "Media -> Secondary",
            Some(NotchView::Media),
            NotchView::Secondary,
        ),
        ("Media -> Timer", Some(NotchView::Media), NotchView::Timer),
        (
            "Media -> AudioMixer",
            Some(NotchView::Media),
            NotchView::AudioMixer,
        ),
        ("Media -> Camera", Some(NotchView::Media), NotchView::Camera),
        (
            "Media -> AiUsage",
            Some(NotchView::Media),
            NotchView::AiUsage,
        ),
        (
            "Secondary -> Compact",
            Some(NotchView::Secondary),
            NotchView::Compact,
        ),
    ];
    for glass in [false, true] {
        for (label, from_tab, to_tab) in cases {
            time_transition(label, from_tab, to_tab, glass)?;
        }
    }
    Ok(())
}
