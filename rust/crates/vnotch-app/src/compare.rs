//! Compare the native presentation buffer with independently captured WPF frames.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use image::{Rgba, RgbaImage};
use windows_sys::Win32::Foundation::SYSTEMTIME;

use super::motion::MainView;
use super::render::Renderer;
use super::timer::Timer;
use super::{Layout, Result};
use std::time::Instant;
use vnotch_core::platform::NotchView;

/// Keep trace I/O out of the window's presentation path. Only the explicit
/// benchmark mode collects timestamps and it runs in its own preview profile.
pub struct PresentTrace {
    start: Instant,
    samples: Vec<(u128, NotchView, bool, bool, bool, bool)>,
}

impl PresentTrace {
    pub fn from_environment(probe: bool) -> Option<Self> {
        (probe && std::env::var_os("VNOTCH_TRACE_PRESENTS").is_some()).then(|| Self {
            start: Instant::now(),
            samples: Vec::with_capacity(4096),
        })
    }

    pub fn record(&mut self, view: &MainView, fresh_audio: bool) {
        self.samples.push((
            self.start.elapsed().as_micros(),
            view.target(),
            view.running(),
            view.playback.snapshot.is_playing,
            fresh_audio,
            view.playback.artwork.current.is_some(),
        ));
    }

    pub fn save(&self) -> Result<()> {
        let path = crate::settings::profile_path()?.join("presents.csv");
        let mut writer = io::BufWriter::new(File::create(path)?);
        writeln!(writer, "us,view,transition,playing,fresh_audio,artwork")?;
        for (us, view, transition, playing, fresh, artwork) in &self.samples {
            writeln!(
                writer,
                "{us},{view:?},{transition},{playing},{fresh},{artwork}"
            )?;
        }
        writer.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_fixtures_reuse_the_initial_custom_optics_at_every_dpi() {
        use crate::settings_glass::PRESETS;
        for series in [GlassSeries::Cpu, GlassSeries::Gpu] {
            let presets = series.presets();
            let mut settings = vnotch_core::settings::NotchSettings::default();
            for _ in [96, 120, 144] {
                for ((tag, preset), expected) in presets.iter().zip(PRESETS) {
                    assert_eq!(*tag, expected);
                    settings.liquid_glass.clone_from(preset);
                    assert_eq!(
                        settings.liquid_glass.use_gpu_refraction,
                        series == GlassSeries::Gpu
                    );
                    if *tag == "custom" {
                        assert_eq!(settings.liquid_glass.edge_bend, 1.65);
                    }
                }
                assert_eq!(presets.len(), PRESETS.len());
            }
        }
    }

    #[test]
    fn transparent_padding_cannot_increase_similarity() {
        let mut reference = RgbaImage::new(100, 100);
        let empty = reference.clone();
        reference.put_pixel(0, 0, Rgba([0, 0, 0, 255]));
        assert_eq!(measure(&reference, &empty), Some((0.0, 0.0)));
        assert_eq!(measure(&empty, &reference), Some((0.0, 0.0)));
        assert_eq!(measure(&empty, &empty), None);
        assert_eq!(measure(&reference, &reference), Some((100.0, 100.0)));
    }

    #[test]
    fn rejects_light_leaking_through_fully_transparent_pixels() {
        let mut native = RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 255]));
        native.put_pixel(1, 0, Rgba([0; 4]));
        let reference = native.clone();
        native.put_pixel(1, 0, Rgba([3, 0, 0, 0]));
        assert_eq!(measure(&reference, &native), None);
    }

    #[test]
    fn disabling_shadow_clears_only_the_shell_exterior_and_restores_on_cancel() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let frame = view.frame(0.0);
        let time = SYSTEMTIME::default();
        renderer.draw(&frame, &time, &view)?;
        let before = renderer.surface.clone();
        view.settings.enable_shadow = false;
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        assert!(before != renderer.surface);
        for (old, new) in before.pixels().zip(renderer.surface.pixels()) {
            assert!(new[3] <= old[3]);
            if new[3] == 255 {
                assert_eq!(old, new);
            }
        }
        view.settings.enable_shadow = true;
        renderer.configure(&view.settings);
        renderer.draw(&frame, &time, &view)?;
        assert!(before == renderer.surface);
        Ok(())
    }

    #[test]
    fn camera_blur_setting_changes_only_the_reveal() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        view.navigate(NotchView::Camera, 0.0);
        view.frame(800.0);
        let pixels = (0..320 * 240)
            .flat_map(|index| {
                if index % 2 == 0 {
                    [255; 4]
                } else {
                    [0, 0, 0, 255]
                }
            })
            .collect();
        view.camera.sample(pixels, (320, 240), 900.0)?;
        for now in [970.0, 1800.0] {
            let frame = view.frame(now);
            let time = SYSTEMTIME::default();
            view.settings.enable_blur_effects = true;
            renderer.configure(&view.settings);
            renderer.draw(&frame, &time, &view)?;
            let before = renderer.surface.clone();
            view.settings.enable_blur_effects = false;
            renderer.configure(&view.settings);
            renderer.draw(&frame, &time, &view)?;
            assert_eq!(before == renderer.surface, now > 1000.0);
        }
        Ok(())
    }

    #[test]
    fn partial_upload_clears_the_previous_outline_on_collapse() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut renderer = Renderer::new(120, false)?;
        let mut displayed = RgbaImage::new(renderer.surface.width(), renderer.surface.height());
        let time = SYSTEMTIME {
            wMonth: 12,
            wDay: 15,
            ..Default::default()
        };
        for (page, start) in [
            (NotchView::Media, 0.0),
            (NotchView::AudioMixer, 800.0),
            (NotchView::Compact, 1600.0),
        ] {
            view.navigate(page, start);
            for offset in [0.0, 85.0, 400.0, 700.0] {
                renderer.draw(&view.frame(start + offset), &time, &view)?;
                let dirty = renderer.dirty;
                for y in dirty.top..dirty.bottom {
                    for x in dirty.left..dirty.right {
                        displayed.put_pixel(x, y, *renderer.surface.get_pixel(x, y));
                    }
                }
                assert!(displayed == renderer.surface);
            }
        }
        assert!(renderer.dirty.right - renderer.dirty.left < displayed.width() / 2);
        Ok(())
    }

    #[test]
    fn playing_redraws_only_bars_until_the_artwork_or_style_changes() -> Result<()> {
        use vnotch_rust::sys::m10::MediaSnapshot;
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            view.music.update(
                &MediaSnapshot {
                    is_playing: true,
                    track: "A".into(),
                    ..Default::default()
                },
                0.0,
            );
            view.settings.enable_dynamic_island_mode = island;
            let mut ui = Renderer::new(120, island)?;
            ui.configure(&view.settings);
            let now = SYSTEMTIME::default();
            for step in 0..6 {
                if step == 2 {
                    let image = RgbaImage::from_pixel(16, 16, Rgba([255, 75, 200, 255]));
                    view.playback.artwork.receive(0, Some(image), 0.0);
                }
                if step == 4 {
                    view.settings.enable_shadow = false;
                    ui.configure(&view.settings);
                }
                view.music.bars.heights = [0.1 + f64::from(step) * 0.15; 5];
                let frame = view.frame(1000.0 + f64::from(step) * 20.0);
                ui.draw(&frame, &now, &view)?;
                let mut reference = Renderer::new(120, island)?;
                reference.configure(&view.settings);
                reference.draw(&frame, &now, &view)?;
                assert!(
                    ui.surface == reference.surface,
                    "spectrum render {island} {step}"
                );
                assert_eq!(ui.dirty.right - ui.dirty.left < 40, step % 2 == 1);
            }
        }
        Ok(())
    }

    #[test]
    fn privacy_damage_and_animated_colors_match_full_redraw() -> Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            view.settings.idle_widget = "none".to_owned();
            let mut ui = Renderer::new(120, island)?;
            let time = SYSTEMTIME::default();
            let state = sample_privacy(0);
            view.privacy.set(crate::privacy::color(&state, false), 0.0);
            for now in [0.0, 111.0, 220.0, 1400.0] {
                let frame = view.frame(now);
                ui.draw(&frame, &time, &view)?;
                if now > 0.0 {
                    assert!(ui.dirty.right - ui.dirty.left < 20);
                }
                let mut expected = Renderer::new(120, island)?;
                expected.draw(&frame, &time, &view)?;
                assert!(ui.surface == expected.surface);
            }
            view.privacy.set(None, 1500.0);
            ui.draw(&view.frame(1800.0), &time, &view)?;
            assert!(ui.dirty.right - ui.dirty.left > 200);
        }
        Ok(())
    }

    #[test]
    fn localized_month_moves_the_clock_and_survives_partial_redraw() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.navigate(NotchView::Media, 0.0);
        let frame = view.frame(900.0);
        let mut time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 17,
            wSecond: 45,
            ..Default::default()
        };
        let mut ui = Renderer::new(120, false)?;
        ui.draw(&frame, &time, &view)?;
        let english = ui.surface.clone();
        view.settings.language = "vi".into();
        ui.configure(&view.settings);
        ui.draw(&frame, &time, &view)?;
        assert!(ui.surface != english);
        time.wSecond = 46;
        ui.draw(&frame, &time, &view)?;
        let mut other = Renderer::new(120, false)?;
        other.configure(&view.settings);
        other.draw(&frame, &time, &view)?;
        assert!(ui.surface == other.surface);
        Ok(())
    }

    #[test]
    fn clock_only_damage_matches_full_redraw() -> Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            let mut renderer = Renderer::new(120, island)?;
            let mut time = SYSTEMTIME {
                wYear: 2026,
                wMonth: 12,
                wDay: 15,
                wDayOfWeek: 2,
                ..Default::default()
            };
            for (target, start) in [(NotchView::Media, 0.0), (NotchView::Timer, 1000.0)] {
                view.navigate(target, start);
                let frame = view.frame(start + 700.0);
                renderer.draw(&frame, &time, &view)?;
                for seconds in [7, 16, 24, 34, 52] {
                    time.wSecond = seconds;
                    renderer.draw(&frame, &time, &view)?;
                    let mut expected = Renderer::new(120, island)?;
                    expected.draw(&frame, &time, &view)?;
                    assert!(renderer.surface == expected.surface);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn changing_playback_invalidates_the_cached_media_panel() -> Result<()> {
        use vnotch_core::power::TICKS_PER_SECOND;
        use vnotch_rust::sys::m10::MediaSnapshot;

        let layout = Layout {
            island: false,
            widget: true,
        };
        let mut view = MainView::new(layout)?;
        let mut renderer = Renderer::new(120, false)?;
        view.toggle(0.0);
        let time = SYSTEMTIME {
            wMonth: 12,
            wDay: 15,
            ..Default::default()
        };
        let frame = view.frame(700.0);
        renderer.draw(&frame, &time, &view)?;
        let empty = renderer.surface.clone();
        let mut song = MediaSnapshot {
            track: "First track".into(),
            artist: "Artist".into(),
            is_playing: true,
            duration_ticks: 60 * TICKS_PER_SECOND,
            position_ticks: 30 * TICKS_PER_SECOND,
            ..Default::default()
        };
        view.playback.update(song.clone());
        renderer.draw(&frame, &time, &view)?;
        let playing = renderer.surface.clone();
        assert!(playing != empty);
        assert!(playing.get_pixel(520, 107)[0] > 150);
        assert!(playing.get_pixel(645, 107)[0] < 50);
        song.is_playing = false;
        view.playback.update(song);
        renderer.draw(&frame, &time, &view)?;
        assert!(renderer.surface != playing);
        view.playback.update(MediaSnapshot::default());
        renderer.draw(&frame, &time, &view)?;
        assert!(renderer.surface == empty);
        Ok(())
    }

    #[test]
    fn artwork_crossfade_preserves_the_wpf_clip_and_restores_the_fallback() -> Result<()> {
        let mut view = MainView::new(Layout {
            widget: true,
            island: false,
        })?;
        let mut renderer = Renderer::new(96, false)?;
        let time = SYSTEMTIME {
            wMonth: 12,
            wDay: 15,
            ..Default::default()
        };
        view.toggle(0.0);
        let frame = view.frame(800.0);
        renderer.draw(&frame, &time, &view)?;
        let original = renderer.surface.clone();
        let red = RgbaImage::from_pixel(48, 48, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(48, 48, Rgba([0, 0, 255, 255]));
        view.playback.artwork.receive(0, Some(red), 800.0);
        view.playback.artwork.receive(0, Some(blue), 1000.0);
        let center = u32::try_from(vnotch_core::platform::round_to_i32_ties_even(
            (f64::from(super::super::render::WIDTH) - frame.expanded_width()) / 2.0 + 63.0,
        ))?;
        for now in [1000.0, 1370.0, 1820.0] {
            let sample = view.frame(now);
            renderer.draw(&sample, &time, &view)?;
            let pixel = renderer.surface.get_pixel(center, 78);
            if now < 1100.0 {
                assert!(pixel[0] > 240 && pixel[2] < 10);
            } else if now < 1800.0 {
                assert!(pixel[0] > 10 && pixel[2] > 10);
            } else {
                assert!(pixel[2] > 240 && pixel[0] < 10);
            }
            assert_eq!(
                renderer.surface.get_pixel(center - 50, 29),
                original.get_pixel(center - 50, 29)
            );
        }
        view.playback.artwork.receive(0, None, 1900.0);
        renderer.draw(&view.frame(1900.0), &time, &view)?;
        assert!(renderer.surface == original);
        Ok(())
    }

    #[test]
    fn repeated_navigation_has_no_drift_or_stale_pixels() -> Result<()> {
        for (island, dpi) in [(false, 96), (true, 120), (false, 144), (true, 192)] {
            let mut renderer = Renderer::new(dpi, island)?;
            let mut view = MainView::new(Layout {
                widget: true,
                island,
            })?;
            let time = SYSTEMTIME {
                wMonth: 12,
                wDay: 15,
                ..Default::default()
            };
            view.mixer.update(sample_mixer(), 0.0);
            view.tray.data = sample_cards();
            view.toggle(0.0);
            renderer.draw(&view.frame(700.0), &time, &view)?;
            let original = renderer.surface.clone();
            let mut now = 1000.0;
            for _ in 0..3 {
                for (x, target) in [
                    (51.0, NotchView::Secondary),
                    (103.0, NotchView::AudioMixer),
                    (77.0, NotchView::Timer),
                    (129.0, NotchView::Camera),
                    (155.0, NotchView::AiUsage),
                    (51.0, NotchView::Secondary),
                    (25.0, NotchView::Media),
                ] {
                    view.press((x, 14.0), now, 0)?;
                    // Non-nav clicks inside the body stay ignored during page transitions.
                    view.press((103.0, 60.0), now + 20.0, 0)?;
                    assert_eq!(view.target(), target);
                    renderer.draw(&view.frame(now + 100.0), &time, &view)?;
                    now += 700.0;
                    renderer.draw(&view.frame(now), &time, &view)?;
                }
                assert!(
                    renderer.surface == original,
                    "Home changed after switch at {dpi} DPI"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn timer_editor_is_safe_when_empty_and_clips_long_input() -> Result<()> {
        let mut renderer = Renderer::new(120, false)?;
        let mut view = MainView::new(Layout {
            widget: true,
            island: false,
        })?;
        view.toggle(0.0);
        view.navigate(NotchView::Timer, 1000.0);
        view.press((330.0, 265.0), 1700.0, 0)?;
        view.timer.release();
        view.timer.character('\u{8}', 0);
        let frame = view.frame(1950.0);
        let time = SYSTEMTIME {
            wMonth: 12,
            wDay: 15,
            ..Default::default()
        };
        renderer.draw(&frame, &time, &view)?;
        let empty = renderer.surface.clone();
        for ch in "WWWWWWWWWWWWWWWW".chars() {
            view.timer.character(ch, 0);
        }
        renderer.draw(&frame, &time, &view)?;
        assert!(empty != renderer.surface);
        for (x, y, pixel) in renderer.surface.enumerate_pixels() {
            if !(431..879).contains(&x) {
                assert_eq!(pixel, empty.get_pixel(x, y));
            }
        }
        Ok(())
    }

    #[test]
    fn shrinking_shell_keeps_every_channel_premultiplied() -> Result<()> {
        let layout = Layout {
            island: false,
            widget: true,
        };
        let mut view = MainView::new(layout)?;
        let mut renderer = Renderer::new(96, layout.island)?;
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 15,
            wDayOfWeek: 2,
            ..Default::default()
        };
        view.toggle(0.0);
        view.navigate(NotchView::Timer, 1000.0);
        view.navigate(NotchView::Media, 2000.0);
        for ms in [2000.0, 2100.0, 2200.0] {
            renderer.draw(&view.frame(ms), &time, &view)?;
            assert!(
                renderer
                    .surface
                    .pixels()
                    .all(|p| p.0[..3].iter().all(|&v| v <= p[3]))
            );
        }
        Ok(())
    }

    #[test]
    fn comparison_images_require_an_exact_output_path() {
        let frame = Path::new("run/pairs/settings/en/system-96.png");
        assert!(!pair_requested(frame, None));
        assert!(!pair_requested(frame, Some(Path::new("1"))));
        assert!(!pair_requested(frame, Some(Path::new("system-96.png"))));
        assert!(!pair_requested(
            frame,
            Some(Path::new("run/pairs/settings/vi/system-96.png"))
        ));
        assert!(pair_requested(frame, Some(frame)));
    }

    #[test]
    fn compares_premultiplied_color_and_alpha() {
        let reference = RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 128]));
        let actual = RgbaImage::from_pixel(1, 1, Rgba([128, 128, 128, 128]));
        assert_eq!(measure(&reference, &actual), Some((100.0, 100.0)));
        assert_eq!(measure(&reference, &RgbaImage::new(1, 2)), None);
    }
}

// Use the larger alpha as the weight of the union. Taking the worst channel
// counts both shifted edges and missing text without diluting either with RGB zeros.
pub(crate) fn measure(reference: &RgbaImage, native: &RgbaImage) -> Option<(f64, f64)> {
    if reference.dimensions() != native.dimensions() {
        return None;
    }
    let mut weight = 0.0;
    let mut error = 0.0;
    let mut exact = 0.0;
    for (expected, actual) in reference.pixels().zip(native.pixels()) {
        if actual.0[..3].iter().any(|&value| value > actual[3]) {
            return None;
        }
        let alpha = expected[3].max(actual[3]);
        if alpha == 0 {
            continue;
        }
        let mut delta = expected[3].abs_diff(actual[3]);
        for channel in 0..3 {
            let premultiplied = (u16::from(expected[channel]) * u16::from(expected[3]) + 127) / 255;
            delta = delta.max(premultiplied.to_le_bytes()[0].abs_diff(actual[channel]));
        }
        weight += f64::from(alpha);
        error += f64::from(delta);
        if delta == 0 {
            exact += f64::from(alpha);
        }
    }
    (weight > 0.0).then(|| (100.0 * (1.0 - error / weight), 100.0 * exact / weight))
}

fn pair_requested(path: &Path, requested: Option<&Path>) -> bool {
    requested == Some(path)
}

// Score every frame. Only allocate and encode the explicitly requested diagnostic PNG.
fn save_pair(reference: &RgbaImage, actual: &RgbaImage, path: &Path) -> Result<()> {
    let request = std::env::var_os("VNOTCH_MAINVIEW_PAIR");
    if !pair_requested(path, request.as_deref().map(Path::new)) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().ok_or("Missing comparison image directory")?)?;
    let (w, h) = actual.dimensions();
    let mut pair = RgbaImage::new(w * 3, h);
    for (x, y, pixel) in reference.enumerate_pixels() {
        let native = actual.get_pixel(x, y);
        let mut left = Rgba([255; 4]);
        let mut right = left;
        let mut diff = left;
        for i in 0..3 {
            let a = u32::from(pixel[3]);
            left[i] = u8::try_from((u32::from(pixel[i]) * a + 160 * (255 - a) + 127) / 255)?;
            right[i] = native[i].saturating_add(u8::try_from(
                (160 * (255 - u32::from(native[3])) + 127) / 255,
            )?);
            diff[i] = left[i].abs_diff(right[i]).saturating_mul(4);
        }
        pair.put_pixel(x, y, left);
        pair.put_pixel(x + w, y, right);
        pair.put_pixel(x + 2 * w, y, diff);
    }
    pair.save(path)?;
    Ok(())
}

fn power_frame(
    directory: &Path,
    language: &str,
    file: &str,
    image: &RgbaImage,
) -> Result<(f64, f64)> {
    let reference =
        crate::frame_batch::open(directory.join("wpf/power").join(language).join(file))?
            .into_rgba8();
    if image.width() != reference.width() || image.height() > reference.height() {
        return Err(format!("Unexpected power panel size for {file}").into());
    }
    let mut native = RgbaImage::new(reference.width(), reference.height());
    image::imageops::replace(&mut native, image, 0, 0);
    let scores = measure(&reference, &native).ok_or("Invalid power menu frame")?;
    save_pair(
        &reference,
        &native,
        &directory.join("pairs/power").join(language).join(file),
    )?;
    Ok(scores)
}

fn sample_power_menu() -> crate::power_view::Menu {
    use crate::power::{BALANCED, PERFORMANCE, Plan, SAVER, Snapshot};

    let mut menu = crate::power_view::Menu::default();
    menu.update(Snapshot {
        active: Some(BALANCED),
        plans: [
            (BALANCED, "Balanced"),
            (SAVER, "Power saver"),
            (PERFORMANCE, "High performance"),
        ]
        .map(|(id, name)| Plan {
            id,
            name: name.into(),
        })
        .into(),
        ..Default::default()
    });
    menu
}
#[expect(
    clippy::too_many_lines,
    reason = "Replay the same interrupted schedule controls as CaptureSchedule at all three scales"
)]
pub fn display_motion(directory: &Path) -> Result<()> {
    use crate::display::{Action, Menu};
    use crate::display_view::View;
    let mut trace = File::create(directory.join("display-motion.csv"))?;
    writeln!(trace, "language,frame,dpi,similarity,exact,height")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        let folder = Path::new("display-motion").join(language);
        let output = directory.join("pairs").join(&folder);
        let input = directory.join("wpf").join(&folder);
        for dpi in [96, 120, 144] {
            let mut view = View::new(dpi)?;
            let mut menu = Menu::sample("Manual");
            view.draw(&menu, &locale, "default")?;
            let scale = f64::from(dpi) / 96.0;
            let height = vnotch_core::platform::round_to_i32_ties_even(530.0 * scale);
            let mut native = RgbaImage::new(view.image.width(), u32::try_from(height)?);
            for frame in 0..=180 {
                let action = match frame {
                    0 | 120 => Some(Action::Schedule),
                    43 | 88 => Some(Action::Solar),
                    48 | 115 => Some(Action::Custom),
                    _ => None,
                };
                if let Some(action) = action {
                    menu.patch(action).ok_or("Schedule change unavailable")?;
                    view.snap_brush_transitions(&menu);
                }
                view.draw(&menu, &locale, "default")?;
                let file = format!("Schedule-{frame}-{dpi}.png");
                let reference = crate::frame_batch::open(input.join(&file))?.into_rgba8();
                if reference.dimensions() != native.dimensions()
                    || view.image.height() > native.height()
                {
                    return Err(format!(
                        "Invalid Display animation dimensions for {language}/{file}"
                    )
                    .into());
                }
                native.fill(0);
                native.as_mut()[..view.image.len()].copy_from_slice(view.image.as_raw());
                let (score, exact) =
                    measure(&reference, &native).ok_or("Invalid schedule frame")?;
                save_pair(&reference, &native, &output.join(file))?;
                writeln!(
                    trace,
                    "{language},{frame},{dpi},{score:.6},{exact:.6},{:.6}",
                    view.height
                )?;
                minimum = minimum.min(score);
                view.advance(1.0 / 60.0);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Minimum Display motion similarity {minimum:.4}% is below 99%").into());
    }
    Ok(())
}

pub fn display(directory: &Path) -> Result<()> {
    status_menu(
        directory,
        "display",
        &["Loading", "Off", "Manual", "Solar", "Custom", "NoLocation"],
        |name, dpi, locale| {
            let mut view = crate::display_view::View::new(dpi)?;
            view.draw(&crate::display::Menu::sample(name), locale, "default")?;
            Ok(view.image)
        },
    )
}

pub fn bluetooth(directory: &Path) -> Result<()> {
    status_menu(
        directory,
        "bluetooth",
        &[
            "Wireless0",
            "Wireless3",
            "Wireless6",
            "Wireless7",
            "Loading",
            "Empty",
            "Devices3",
            "Devices6",
            "Devices7",
            "Error",
        ],
        |name, dpi, locale| {
            let mut view = crate::bluetooth_view::View::new(dpi)?;
            view.draw(&crate::bluetooth::Menu::sample(name), locale, "default")?;
            Ok(view.image)
        },
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "Compare every frame and trajectory against each cached WPF fixture"
)]
pub fn settings_dropdown(directory: &Path) -> Result<()> {
    let mut output = File::create(directory.join("settings-dropdown.csv"))?;
    writeln!(
        output,
        "language,dpi,phase,frame,similarity,exact,motion_delta"
    )?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let input = directory.join("wpf/settings-dropdown").join(language);
        let rows = fs::read_to_string(input.join("motion.csv"))?;
        let dest = directory.join("pairs/settings-dropdown").join(language);
        for dpi in [96, 120, 144] {
            let mut poses = rows.lines().skip(1);
            let mut ui = super::settings_view::SettingsView::new(dpi)?;
            for phase in ["language", "idle"] {
                let mut editor = dropdown_editor(&mut ui, language, phase)?;
                for frame in 0..=68 {
                    dropdown_input(&mut ui, &mut editor, frame)?;
                    let state = editor.input.dropdown.ok_or("No dropdown")?;
                    let row = poses.next().ok_or("Missing WPF dropdown frame")?;
                    let (actual, pose) = ui.dropdown_frame().ok_or("Missing Rust popup")?;
                    let delta = dropdown_delta(row, (phase, frame), state, pose)?;
                    let file = format!("{phase}-{dpi}-{frame:02}.png");
                    let reference = crate::frame_batch::open(input.join(&file))?.into_rgba8();
                    let (score, exact) =
                        measure(&reference, actual).ok_or("Invalid dropdown pixels")?;
                    save_pair(&reference, actual, &dest.join(&file))?;
                    writeln!(
                        output,
                        "{language},{dpi},{phase},{frame},{score:.6},{exact:.6},{delta:.12}"
                    )?;
                    minimum = minimum.min(score);
                }
                if ui.dropdown_moving() {
                    return Err("Dropdown did not settle".into());
                }
            }
            if poses.next().is_some() {
                return Err("Unexpected WPF dropdown duration".into());
            }
        }
    }
    if minimum < 99.0 {
        return Err(
            format!("Minimum settings dropdown similarity {minimum:.6}% is below 99%").into(),
        );
    }
    Ok(())
}

// Match ControlCenterDragTests.SettingsFixture, including its offline startup switches.
fn settings_fixture(language: &str, entrance: bool) -> vnotch_core::settings::NotchSettings {
    vnotch_core::settings::NotchSettings {
        language: language.into(),
        auto_start: false,
        auto_check_updates: false,
        enable_weather: false,
        has_seen_cpp26_notice: entrance,
        ..Default::default()
    }
}

#[cfg(test)]
#[test]
fn prepared_first_search_matches_the_cold_frame() -> Result<()> {
    use super::settings_editor::{Editor, Section};
    use super::settings_view::SettingsView;
    for language in ["en", "vi"] {
        for dpi in [96, 120, 144] {
            let data = settings_fixture(language, false);
            let mut cold = SettingsView::new(dpi)?;
            let mut warm = SettingsView::new(dpi)?;
            let mut original = Editor::new(&data, Section::Appearance);
            let mut prepared = Editor::new(&data, Section::Appearance);
            cold.draw(&original)?;
            warm.draw(&prepared)?;
            let start = Instant::now();
            cold.apply_search(&mut original, "Dynamic Island".into())?;
            cold.draw(&original)?;
            let cold_ms = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            warm.prepare_search(&prepared)?;
            while warm.waiting_for_search() {
                if start.elapsed().as_secs() >= 15 {
                    return Err("Timed out preparing Settings search".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let indexing_ms = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            warm.apply_search(&mut prepared, "Dynamic Island".into())?;
            warm.draw(&prepared)?;
            let warm_ms = start.elapsed().as_secs_f64() * 1000.0;
            assert!(cold.presented() == warm.presented());
            assert_eq!(cold.page_pose(), warm.page_pose());
            writeln!(
                io::stderr(),
                "First query {language} {dpi} DPI: cold={cold_ms:.2}ms index={indexing_ms:.2}ms prepared={warm_ms:.2}ms"
            )?;
        }
    }
    Ok(())
}

fn dropdown_editor(
    ui: &mut super::settings_view::SettingsView,
    language: &str,
    phase: &str,
) -> Result<super::settings_editor::Editor> {
    use super::settings_editor::{Action, Choice, Editor, Section};
    let data = settings_fixture(language, false);
    let (section, kind) = if phase == "language" {
        (Section::System, Choice::Language)
    } else {
        (Section::Appearance, Choice::Idle)
    };
    let mut editor = Editor::new(&data, section);
    if kind == Choice::Idle {
        editor.scroll = 1728.0;
    }
    ui.draw(&editor)?;
    editor.edit(Action::Dropdown(kind), 0.0);
    ui.draw(&editor)?;
    Ok(editor)
}

fn dropdown_input(
    ui: &mut super::settings_view::SettingsView,
    editor: &mut super::settings_editor::Editor,
    frame: u32,
) -> Result<()> {
    let popup = editor
        .input
        .dropdown
        .as_mut()
        .ok_or("Popup was dismissed")?;
    match frame {
        9 => {
            popup.hover(Some(3));
        }
        15 => {
            popup.hover(Some(0));
        }
        20 => {
            popup.hover(Some(2));
        }
        58 => popup.wheel(-120),
        63 => popup.scroll_to(popup.max_scroll()),
        67 => popup.scroll_to(0.0),
        _ => {}
    }
    if frame > 0 {
        ui.update_dropdown(editor, 1.0 / 60.0, false)?;
    }
    Ok(())
}

fn dropdown_delta(
    row: &str,
    (phase, frame): (&str, u32),
    state: super::settings_editor::Dropdown,
    pose: [f64; 6],
) -> Result<f64> {
    let fields: Vec<_> = row.split(',').collect();
    if fields.len() != 11
        || fields[0] != phase
        || fields[1].parse::<u32>()? != frame
        || Some(fields[2].parse::<usize>()?) != state.selected
        || fields[3].parse::<usize>()? != state.current
    {
        return Err(format!("Unexpected dropdown input {row} for {phase}/{frame}").into());
    }
    let mut max_delta = 0.0_f64;
    for (field, actual) in fields[4..]
        .iter()
        .zip(std::iter::once(state.offset).chain(pose))
    {
        let expected = field.parse::<f64>()?;
        let delta = (expected - actual).abs();
        if !delta.is_finite() || delta > 1e-6 {
            return Err(
                format!("Dropdown {phase}/{frame} expected {expected}, received {actual}").into(),
            );
        }
        max_delta = max_delta.max(delta);
    }
    Ok(max_delta)
}

pub fn settings_entrance(directory: &Path) -> Result<()> {
    let mut output = File::create(directory.join("settings-entrance.csv"))?;
    writeln!(
        output,
        "language,dpi,frame,similarity,exact,motion_delta,render_us"
    )?;
    let mut minimum = 100.0_f64;
    let mut largest_delta = 0.0_f64;
    for language in ["en", "vi"] {
        for dpi in [96, 120, 144] {
            let (score, delta) = entrance_frames(directory, &mut output, language, dpi)?;
            minimum = minimum.min(score);
            largest_delta = largest_delta.max(delta);
        }
    }
    if minimum < 99.0 || largest_delta > 0.00001 {
        return Err(format!(
            "Settings entrance minimum {minimum:.6}%, motion delta {largest_delta:.8}"
        )
        .into());
    }
    Ok(())
}

fn entrance_delta(row: &str, frame: u32, pose: [f64; 10]) -> Result<f64> {
    let mut fields = row.split(',');
    if fields
        .next()
        .ok_or("Missing entrance index")?
        .parse::<u32>()?
        != frame
    {
        return Err("Settings entrance frame out of order".into());
    }
    let mut delta = 0.0_f64;
    for value in [
        super::settings_view::SettingsView::WIDTH,
        super::settings_view::SettingsView::HEIGHT,
    ]
    .into_iter()
    .chain(pose)
    {
        let expected = fields
            .next()
            .ok_or("Incomplete settings entrance pose")?
            .parse::<f64>()?;
        if !value.is_finite() || !expected.is_finite() {
            return Err("Non-finite settings entrance pose".into());
        }
        delta = delta.max((value - expected).abs());
    }
    if fields.next().is_some() {
        return Err("Unexpected settings entrance pose field".into());
    }
    Ok(delta)
}

#[expect(
    clippy::too_many_lines,
    reason = "Step and compare one uninterrupted settings trace for each language and DPI"
)]
fn entrance_frames(
    directory: &Path,
    output: &mut File,
    language: &str,
    dpi: u32,
) -> Result<(f64, f64)> {
    use super::settings_editor::{Editor, Section};
    let data = settings_fixture(language, true);
    let editor = Editor::new(&data, Section::Appearance);
    let mut view = super::settings_view::SettingsView::new(dpi)?;
    let input = directory.join("wpf/settings-entrance").join(language);
    let motion = fs::read_to_string(input.join("motion.csv"))?;
    let mut rows = motion.lines().skip(1);
    let mut minimum = 100.0_f64;
    let mut largest_delta = 0.0_f64;
    view.open_from([-445.0, -100.0, 230.0, 32.0])?;
    for frame in 0..=84 {
        let start = std::time::Instant::now();
        if frame == 0 {
            view.draw(&editor)?;
        } else {
            // A WPF clock with DesiredFrameRate uses whole 100 ns ticks at each boundary.
            let ticks = |index: u32| index * 10_000_000 / 60;
            let delta_ticks = ticks(frame) - ticks(frame - 1);
            view.advance_entrance(&editor, f64::from(delta_ticks) / 10_000_000.0)?;
        }
        let us = start.elapsed().as_secs_f64() * 1e6;
        let delta = entrance_delta(
            rows.next().ok_or("Missing settings entrance pose")?,
            frame,
            view.entrance_pose(),
        )?;
        let file = format!("entry-{frame:02}-{dpi}.png");
        let expected = crate::frame_batch::open(input.join(&file))?.into_rgba8();
        let actual = view.presented();
        let (score, exact) = measure(&expected, actual)
            .ok_or_else(|| format!("Invalid native entrance frame {file}"))?;
        if score < minimum || frame == 84 {
            save_pair(
                &expected,
                actual,
                &directory
                    .join("pairs/settings-entrance")
                    .join(language)
                    .join(file),
            )?;
        }
        writeln!(
            output,
            "{language},{dpi},{frame},{score:.6},{exact:.6},{delta:.9},{us:.2}"
        )?;
        minimum = minimum.min(score);
        largest_delta = largest_delta.max(delta);
    }
    if rows.next().is_some() || view.entering() {
        return Err("Settings entrance did not settle at the end of the trace".into());
    }
    Ok((minimum, largest_delta))
}

type PageTrace = (&'static str, &'static [(&'static str, Turn, u32)]);
fn page_trace(search: bool) -> PageTrace {
    use super::settings_editor::Section;
    if search {
        (
            "settings-search-turn",
            &[
                ("Island", Turn::Search("Dynamic Island"), 51),
                ("Missing", Turn::Search("qxz913tt"), 50),
                ("Bluetooth", Turn::Search("bluetooth"), 41),
                ("Clear", Turn::Search(""), 108),
            ],
        )
    } else {
        (
            "settings-page-turn",
            &[
                ("Privacy", Turn::Page(Section::Privacy), 64),
                ("Behavior", Turn::Page(Section::Behavior), 62),
            ],
        )
    }
}

pub fn settings_page_turn(directory: &Path, search: bool) -> Result<()> {
    let trace = page_trace(search);
    let group = trace.0;
    let mut output = File::create(directory.join(format!("{group}.csv")))?;
    writeln!(
        output,
        "language,dpi,section,frame,similarity,exact,motion_delta,render_us"
    )?;
    let mut minimum = 100.0_f64;
    let mut largest_delta = 0.0_f64;
    for language in ["en", "vi"] {
        for dpi in [96, 120, 144] {
            let (score, delta) = page_turn_frames(directory, &mut output, (language, dpi), trace)?;
            minimum = minimum.min(score);
            largest_delta = largest_delta.max(delta);
        }
    }
    if minimum < 99.0 || largest_delta > 0.00001 {
        return Err(
            format!("{group} minimum {minimum:.6}%, motion delta {largest_delta:.8}").into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Turn {
    Page(super::settings_editor::Section),
    Search(&'static str),
}

fn page_turn_delta(row: &str, section: &str, frame: u32, pose: [f64; 8]) -> Result<f64> {
    let mut fields = row.split(',');
    if fields.next() != Some(section)
        || fields.next().ok_or("Missing page frame")?.parse::<u32>()? != frame
    {
        return Err(format!("Expected {section} frame {frame}, received {row}").into());
    }
    let mut delta = 0.0_f64;
    for value in pose {
        let expected = fields
            .next()
            .ok_or("Incomplete page turn pose")?
            .parse::<f64>()?;
        if !value.is_finite() || !expected.is_finite() {
            return Err("Non-finite page turn pose".into());
        }
        delta = delta.max((value - expected).abs());
    }
    if fields.next().is_some() {
        return Err("Unexpected page turn pose field".into());
    }
    Ok(delta)
}

#[expect(
    clippy::too_many_lines,
    reason = "Step and compare one uninterrupted settings trace for each language and DPI"
)]
fn page_turn_frames(
    directory: &Path,
    output: &mut File,
    (language, dpi): (&str, u32),
    (group, phases): PageTrace,
) -> Result<(f64, f64)> {
    use super::settings_editor::{Action, Editor, Section};
    let data = settings_fixture(language, false);
    let mut editor = Editor::new(&data, Section::Appearance);
    let mut view = super::settings_view::SettingsView::new(dpi)?;
    view.draw(&editor)?;
    let input = directory.join("wpf").join(group).join(language);
    let dest = directory.join("pairs").join(group).join(language);
    let motion = fs::read_to_string(input.join("motion.csv"))?;
    let mut rows = motion.lines().skip(1);
    let mut minimum = 100.0_f64;
    let mut largest_delta = 0.0_f64;
    let mut index = 0_u32;
    // CaptureSettingsTransitions starts each phase on the preceding phase's last tick.
    for &(name, turn, last) in phases {
        let mut section_minimum = 100.0_f64;
        for frame in 0..=last {
            let start = Instant::now();
            if frame == 0 {
                match turn {
                    Turn::Page(section) => {
                        view.select_page(&editor, section)?;
                        editor.edit(Action::Page(section), 0.0);
                    }
                    Turn::Search(query) => view.apply_search(&mut editor, query.into())?,
                }
                view.draw(&editor)?;
            } else {
                let ticks = |i: u32| i * 10_000_000 / 60;
                let elapsed = ticks(index + 1) - ticks(index);
                index += 1;
                view.advance_page(&editor, f64::from(elapsed) / 10_000_000.0)?;
            }
            let us = start.elapsed().as_secs_f64() * 1e6;
            let delta = page_turn_delta(
                rows.next().ok_or("Missing page turn pose")?,
                name,
                frame,
                view.page_pose(),
            )?;
            let file = format!("{name}-{frame:02}-{dpi}.png");
            let expected = crate::frame_batch::open(input.join(&file))?.into_rgba8();
            let actual = view.presented();
            let (score, exact) = measure(&expected, actual)
                .ok_or_else(|| format!("Invalid native page turn frame {file}"))?;
            if score < section_minimum || frame == last {
                save_pair(&expected, actual, &dest.join(file))?;
            }
            writeln!(
                output,
                "{language},{dpi},{name},{frame},{score:.6},{exact:.6},{delta:.9},{us:.2}"
            )?;
            section_minimum = section_minimum.min(score);
            largest_delta = largest_delta.max(delta);
        }
        minimum = minimum.min(section_minimum);
        if view.turning_page() || view.navigation.moving() {
            return Err(format!("{name} did not settle at the end of the trace").into());
        }
    }
    if rows.next().is_some() {
        return Err("Unexpected extra settings page turn frames".into());
    }
    Ok((minimum, largest_delta))
}

pub fn settings_navigation(directory: &Path) -> Result<()> {
    let mut output = File::create(directory.join("settings-navigation.csv"))?;
    writeln!(output, "language,dpi,frame,similarity,exact,motion_delta")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        for dpi in [96, 120, 144] {
            minimum = minimum.min(navigation_frames(directory, &mut output, language, dpi)?);
        }
    }
    if minimum < 99.0 {
        return Err(
            format!("Minimum settings navigation similarity {minimum:.6}% is below 99%").into(),
        );
    }
    Ok(())
}

fn navigation_pixels(view: &super::settings_view::SettingsView) -> RgbaImage {
    let clip = view.nav_clip();
    image::imageops::crop_imm(
        &view.image,
        clip.left,
        clip.top,
        clip.right - clip.left,
        clip.bottom - clip.top,
    )
    .to_image()
}

fn navigation_frames(directory: &Path, output: &mut File, language: &str, dpi: u32) -> Result<f64> {
    use super::settings_editor::{Editor, Section};
    let data = settings_fixture(language, false);
    let mut editor = Editor::new(&data, Section::Appearance);
    let mut view = super::settings_view::SettingsView::new(dpi)?;
    view.draw(&editor)?;
    let input = directory.join("wpf/settings-navigation").join(language);
    let motion = fs::read_to_string(input.join("motion.csv"))?;
    let mut rows = motion.lines().skip(1);
    let mut minimum = 100.0_f64;
    for frame in 0..=90 {
        navigation_input(&mut view, &mut editor, frame)?;
        let row = rows.next().ok_or("Missing settings navigation pose")?;
        let delta = navigation_delta(row, frame, view.navigation.pose())?;
        let file = format!("nav-{dpi}-{frame:02}.png");
        let expected = crate::frame_batch::open(input.join(&file))?.into_rgba8();
        let actual = navigation_pixels(&view);
        let (score, exact) = measure(&expected, &actual).ok_or("Invalid navigation pixels")?;
        let dest = directory.join("pairs/settings-navigation").join(language);
        save_pair(&expected, &actual, &dest.join(&file))?;
        writeln!(
            output,
            "{language},{dpi},{frame},{score:.6},{exact:.6},{delta:.12}"
        )?;
        minimum = minimum.min(score);
    }
    if rows.next().is_some() || view.navigation.moving() {
        return Err("Unexpected settings navigation duration".into());
    }
    Ok(minimum)
}

fn navigation_input(
    view: &mut super::settings_view::SettingsView,
    editor: &mut super::settings_editor::Editor,
    frame: u32,
) -> Result<()> {
    use super::settings_editor::{Action, Section};
    let nav = &mut view.navigation;
    match frame {
        1 | 9 | 21 | 38 => {
            let y = match frame {
                1 => 167.5,
                9 => 283.5,
                21 => 196.5,
                _ => 225.5,
            };
            nav.hover(nav.row_at((80.0, y)), false);
        }
        15 | 25 => {
            let section = if frame == 15 {
                Section::Privacy
            } else {
                Section::Behavior
            };
            editor.edit(Action::Page(section), 0.0);
            nav.select(section, false);
        }
        33 | 49 => {
            nav.hover(None, false);
        }
        _ => {}
    }
    if frame != 0 {
        nav.advance(1.0 / 60.0, false);
    }
    view.draw_navigation(editor)
}

fn navigation_delta(row: &str, frame: u32, pose: [f64; 6]) -> Result<f64> {
    let mut columns = row.split(',');
    if columns
        .next()
        .ok_or("Missing navigation frame number")?
        .parse::<u32>()?
        != frame
    {
        return Err(format!("Unexpected navigation frame {frame}").into());
    }
    let mut maximum = 0.0_f64;
    for value in pose {
        let reference = columns
            .next()
            .ok_or("Missing navigation transform")?
            .parse::<f64>()?;
        let delta = (reference - value).abs();
        if !delta.is_finite() || delta > 0.000_001 {
            return Err(format!(
                "Settings navigation frame {frame} expected {reference}, got {value}"
            )
            .into());
        }
        maximum = maximum.max(delta);
    }
    Ok(maximum)
}

#[expect(
    clippy::too_many_lines,
    reason = "Check dimensions, scores and paired images for every reference frame"
)]
fn status_menu(
    directory: &Path,
    section: &str,
    names: &[&str],
    draw: impl Fn(&str, u32, &vnotch_core::i18n::LocaleService) -> Result<image::RgbaImage>,
) -> Result<()> {
    let mut trace = File::create(directory.join(format!("{section}.csv")))?;
    writeln!(trace, "language,section,dpi,similarity,exact")?;
    let mut minimum = 100.0_f64;
    let languages = if section == "bluetooth" {
        vnotch_core::i18n::DEFAULT_LANGUAGE_ORDER
    } else {
        &["en", "vi"]
    };
    for &language in languages {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        let dest = directory.join("pairs").join(section).join(language);
        for name in names {
            for dpi in [96, 120, 144] {
                let native = draw(name, dpi, &locale)?;
                let file = format!("{name}-{dpi}.png");
                let reference = crate::frame_batch::open(
                    directory
                        .join("wpf")
                        .join(section)
                        .join(language)
                        .join(&file),
                )?
                .into_rgba8();
                if native.dimensions() != reference.dimensions() {
                    writeln!(
                        std::io::stderr(),
                        "{section} {language}/{file} {:?} vs {:?}",
                        native.dimensions(),
                        reference.dimensions()
                    )?;
                    minimum = 0.0;
                    writeln!(trace, "{language},{name},{dpi},0,0")?;
                    continue;
                }
                let (score, exact) =
                    measure(&reference, &native).ok_or("Invalid status menu frame")?;
                save_pair(&reference, &native, &dest.join(file))?;
                writeln!(trace, "{language},{name},{dpi},{score:.6},{exact:.6}")?;
                minimum = minimum.min(score);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Minimum {section} similarity {minimum:.4}% is below 99%").into());
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "Compare all submenu fixtures against the same WPF capture matrix"
)]
pub fn network(directory: &Path) -> Result<()> {
    use crate::network::Page;
    use crate::network_view::{Menu, View};
    let sample = crate::network::sample();
    let mut trace = File::create(directory.join("network.csv"))?;
    writeln!(trace, "language,section,dpi,similarity,exact,width,height")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        let dest = directory.join("pairs/network").join(language);
        for (page, name) in [
            (Page::Network, "Network"),
            (Page::Wifi, "wifi"),
            (Page::Adapters, "adapters"),
            (Page::Details, "details"),
            (Page::Dns, "dns"),
            (Page::Proxy, "proxy"),
            (Page::Diagnostics, "diag"),
        ] {
            for dpi in [96, 120, 144] {
                let mut menu = Menu::new(page, &sample, &locale, true);
                let mut view = View::new(dpi)?;
                let mut capture = |name: &str, view: &View| -> Result<()> {
                    let file = format!("{name}-{dpi}.png");
                    let reference = crate::frame_batch::open(
                        directory.join("wpf/network").join(language).join(&file),
                    )?
                    .into_rgba8();
                    if view.image.dimensions() != reference.dimensions() {
                        return Err(format!(
                            "Unexpected network panel size for {file}: {:?} vs {:?}",
                            view.image.dimensions(),
                            reference.dimensions()
                        )
                        .into());
                    }
                    let (score, exact) =
                        measure(&reference, &view.image).ok_or("Invalid network menu frame")?;
                    save_pair(&reference, &view.image, &dest.join(file))?;
                    writeln!(
                        trace,
                        "{language},{name},{dpi},{score:.6},{exact:.6},{:.4},{:.4}",
                        view.width, view.height
                    )?;
                    minimum = minimum.min(score);
                    Ok(())
                };
                view.draw(&menu, &locale, "default")?;
                capture(name, &view)?;
                if page == Page::Network {
                    for frame in 0..=60 {
                        match frame {
                            0 | 17 => menu.focus = Some(0),
                            12 => {
                                menu.focus = menu.rows.iter().position(|row| {
                                    row.action == crate::network::Action::Open(Page::Wifi)
                                });
                            }
                            32 => menu.focus = None,
                            _ => {}
                        }
                        view.draw(&menu, &locale, "default")?;
                        capture(&format!("Hover-{frame}"), &view)?;
                        view.advance(1.0 / 60.0);
                    }
                }
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Minimum network similarity {minimum:.4}% is below 99%").into());
    }
    Ok(())
}

pub fn system_tray_motion(directory: &Path) -> Result<()> {
    use crate::system_tray::{State, View};
    let mut trace = File::create(directory.join("system-tray-motion.csv"))?;
    writeln!(
        trace,
        "language,phase,dpi,frame,similarity,exact,exact_zero_rgba"
    )?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        let state = State {
            hidden: false,
            invisible: false,
        };
        for dpi in [96, 120, 144] {
            let mut view = View::new(dpi, &locale, &state)?;
            for (phase, anchor) in [
                ("bottom", (0.5, 1.0)),
                ("right", (1.0, 1.0)),
                ("left", (0.0, 0.0)),
                ("reduced", (0.5, 1.0)),
            ] {
                let scene = (language, dpi, phase, anchor);
                let score = taskbar_entrance(directory, &mut trace, &mut view, scene)?;
                minimum = minimum.min(score);
            }
        }
    }
    if minimum < 99.0 {
        return Err(
            format!("Minimum taskbar opening similarity {minimum:.6}% is below 99%").into(),
        );
    }
    Ok(())
}

fn taskbar_entrance(
    directory: &Path,
    trace: &mut File,
    view: &mut crate::system_tray::View,
    (language, dpi, phase, anchor): (&str, u32, &str, (f64, f64)),
) -> Result<f64> {
    let mut menu = crate::system_tray::Menu::default();
    menu.reduced = phase == "reduced";
    let last = if menu.reduced { 5 } else { 12 };
    let mut minimum = 100.0_f64;
    for frame in 0..=last {
        let name = format!("{language}/{phase}-{frame:02}-{dpi}.png");
        let expected =
            crate::frame_batch::open(directory.join("wpf/system-tray-motion").join(&name))?
                .into_rgba8();
        let elapsed = f64::from(frame) * 1000.0 / 60.0;
        let native = view.opening(&menu, (elapsed, elapsed), anchor)?;
        if frame == 0 {
            // The alpha union is empty. Require identical dimensions and zero RGBA.
            if &expected != native || native.as_raw().iter().any(|&b| b != 0) {
                return Err(format!("Visible taskbar menu at start of {name}").into());
            }
            writeln!(trace, "{language},{phase},{dpi},{frame},,,true")?;
            continue;
        }
        let (score, exact) = measure(&expected, native)
            .ok_or_else(|| format!("Invalid taskbar animation frame {name}"))?;
        save_pair(
            &expected,
            native,
            &directory.join("pairs/system-tray-motion").join(&name),
        )?;
        writeln!(
            trace,
            "{language},{phase},{dpi},{frame},{score:.6},{exact:.6},false"
        )?;
        minimum = minimum.min(score);
    }
    Ok(minimum)
}

#[expect(
    clippy::too_many_lines,
    reason = "Compare each state against its own taskbar template, locale and DPI"
)]
pub fn system_tray(directory: &Path) -> Result<()> {
    use crate::system_tray::{Menu, State, View};
    let mut trace = File::create(directory.join("system-tray.csv"))?;
    writeln!(trace, "language,section,dpi,similarity,exact")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        let dest = directory.join("pairs/system-tray").join(language);
        for dpi in [96, 120, 144] {
            for (hidden, visibility) in [(false, "visible"), (true, "hidden")] {
                for (private, privacy) in [(false, "normal"), (true, "private")] {
                    let mut view = View::new(
                        dpi,
                        &locale,
                        &State {
                            hidden,
                            invisible: private,
                        },
                    )?;
                    let mut menu = Menu::default();
                    let states = if hidden || private { 1 } else { 8 };
                    for state in 0..states {
                        let section = if state == 0 {
                            format!("{visibility}-{privacy}")
                        } else {
                            menu.navigate(false, 0.0);
                            format!("hover-{}", state - 1)
                        };
                        let native = view.opening(&menu, (200.0, 200.0), (0.5, 1.0))?;
                        let file = format!("{section}-{dpi}.png");
                        let reference = crate::frame_batch::open(
                            directory.join("wpf/system-tray").join(language).join(&file),
                        )?
                        .into_rgba8();
                        let (similarity, exact) = measure(&reference, native).ok_or_else(|| {
                            format!(
                                "Invalid system tray frame {language}/{file}: {:?} vs {:?}",
                                reference.dimensions(),
                                native.dimensions()
                            )
                        })?;
                        save_pair(&reference, native, &dest.join(&file))?;
                        writeln!(
                            trace,
                            "{language},{section},{dpi},{similarity:.6},{exact:.6}"
                        )?;
                        minimum = minimum.min(similarity);
                    }
                }
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Minimum system tray similarity {minimum:.6}% is below 99%").into());
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "Capture the static and resizing states with the same menu, locale and DPI"
)]
pub fn power(directory: &Path) -> Result<()> {
    let mut trace = File::create(directory.join("power.csv"))?;
    writeln!(trace, "language,section,dpi,similarity,exact")?;
    let mut minimum = 100.0_f64;
    let reading = vnotch_core::power::BatterySnapshot {
        has_battery: true,
        percentage: 73,
        ..Default::default()
    };
    for language in ["en", "vi"] {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        locale.set_language(language);
        for dpi in [96, 120, 144] {
            let mut menu = sample_power_menu();
            let mut view = crate::power_view::View::new(dpi)?;
            view.draw(&menu, Some(&reading), &locale, "default")?;
            let (score, exact) = power_frame(
                directory,
                language,
                &format!("Power-{dpi}.png"),
                &view.image,
            )?;
            writeln!(trace, "{language},Power,{dpi},{score:.6},{exact:.6}")?;
            minimum = minimum.min(score);
            for frame in 0..=60 {
                match frame {
                    0 | 17 => {
                        menu.focus = Some(crate::power_view::Action::Plan(crate::power::BALANCED));
                    }
                    12 => {
                        menu.focus =
                            Some(crate::power_view::Action::Plan(crate::power::PERFORMANCE));
                    }
                    32 => menu.focus = None,
                    _ => {}
                }
                view.draw(&menu, Some(&reading), &locale, "default")?;
                let (score, exact) = power_frame(
                    directory,
                    language,
                    &format!("Hover-{frame}-{dpi}.png"),
                    &view.image,
                )?;
                writeln!(
                    trace,
                    "{language},Hover-{frame},{dpi},{score:.6},{exact:.6}"
                )?;
                minimum = minimum.min(score);
                view.advance(1.0 / 60.0 / 1.75, false);
            }
            let mut opening = crate::power_view::View::new(dpi)?;
            opening.draw(
                &crate::power_view::Menu::default(),
                Some(&reading),
                &locale,
                "default",
            )?;
            for frame in 0..=60 {
                opening.draw(&menu, Some(&reading), &locale, "default")?;
                let (score, exact) = power_frame(
                    directory,
                    language,
                    &format!("Resize-{frame}-{dpi}.png"),
                    &opening.image,
                )?;
                writeln!(
                    trace,
                    "{language},Resize-{frame},{dpi},{score:.6},{exact:.6}"
                )?;
                minimum = minimum.min(score);
                opening.advance(1.0 / 60.0 / 1.75, false);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Minimum power menu similarity {minimum:.4}% is below 99%").into());
    }
    Ok(())
}

pub fn controls(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("controls.csv"))?;
    writeln!(report, "{FRAME_HEADER}")?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        let layout = Layout {
            island,
            widget: true,
        };
        let name = mode_name(layout);
        let source = directory.join("wpf").join(name);
        let time = capture_time(&source.join("controls-date.txt"))?;
        let reference = fs::read_to_string(source.join("controls.csv"))?;
        for dpi in [96, 120, 144] {
            let mut capture = Capture {
                directory,
                report: &mut report,
                benchmark: false,
                dpi,
                name,
                renderer: Renderer::new(dpi, island)?,
                view: MainView::new(layout)?,
                time,
            };
            minimum = minimum.min(capture.control_sequence(&reference)?);
            minimum = minimum.min(capture.battery_sequence(&source)?);
        }
    }
    if minimum < 99.0 {
        return Err(format!("Control Center similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

pub fn music(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("music.csv"))?;
    writeln!(
        report,
        "mode,dpi,phase,frame,similarity,exact,alpha,width,height"
    )?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        let layout = Layout {
            island,
            widget: false,
        };
        for dpi in [96, 120, 144] {
            minimum = minimum.min(music_scene(directory, &mut report, layout, dpi)?);
        }
    }
    if minimum < 99.0 {
        return Err(format!("Music similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn music_scene(directory: &Path, report: &mut File, layout: Layout, dpi: u32) -> Result<f64> {
    use vnotch_rust::sys::m10::MediaSnapshot;
    let mut minimum = 100.0_f64;
    let mode = mode_name(layout);
    let input = directory.join("wpf/music").join(mode);
    let output = directory.join("pairs/music").join(mode);
    let mut view = music_view(layout, &input, false)?;
    let mut ui = Renderer::new(dpi, layout.island)?;
    for (phase, start) in [("play", 0.0), ("stop", 2500.0)] {
        if phase == "stop" {
            view.music.update(&MediaSnapshot::default(), 1000.0);
        }
        for index in 0..=36 {
            let frame = view.frame(start + f64::from(index) * 1000.0 / 60.0);
            ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
            let name = format!("{phase}-{dpi}-{index:02}.png");
            let (score, exact) =
                compare_frame(&input.join(&name), &output.join(&name), &ui.surface)?;
            minimum = minimum.min(score);
            let alpha = frame.music.map_or(0.0, |pose| pose.alpha);
            writeln!(
                report,
                "{mode},{dpi},{phase},{index},{score:.6},{exact:.6},{alpha:.6},{:.6},{:.6}",
                frame.width, frame.height
            )?;
        }
    }
    Ok(minimum)
}

fn music_view(layout: Layout, input: &Path, is_playing: bool) -> Result<MainView> {
    let pattern = cover_pattern(&input.join("camera-input.bgra"))?;
    let image = image::imageops::crop_imm(&pattern, 160, 0, 160, 160).to_image();
    let mut view = MainView::new(layout)?;

    view.playback.artwork.receive(0, Some(image), 0.0);
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Sample".into(),
        is_playing,
        ..Default::default()
    });
    view.music.update(&view.playback.snapshot, 0.0);
    view.music.bars.heights = [0.3, 0.68, 0.94, 0.52, 0.24];
    view.music.bars.opacity = 1.0;

    Ok(view)
}

pub fn playback(directory: &Path, handoff: bool) -> Result<()> {
    let name = if handoff { "playback-copy" } else { "playback" };
    let mut report = File::create(directory.join(format!("{name}.csv")))?;
    writeln!(report, "mode,dpi,frame,similarity,exact,icon,play,check")?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        for dpi in [96, 120, 144, 192] {
            let layout = Layout {
                widget: false,
                island,
            };
            minimum = minimum.min(playback_scene(directory, &mut report, (layout, dpi), name)?);
        }
    }
    if minimum < 99.0 {
        return Err(format!("Playback feedback similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn playback_scene(
    directory: &Path,
    report: &mut File,
    (layout, dpi): (Layout, u32),
    scene: &str,
) -> Result<f64> {
    let mode = mode_name(layout);
    let group = Path::new(scene).join(mode);
    let input = directory.join("wpf").join(&group);
    let output = directory.join("pairs").join(&group);
    let mut ui = Renderer::new(dpi, layout.island)?;
    let mut view = music_view(layout, &input, true)?;
    let mut minimum = 100.0_f64;
    view.frame(1000.0);
    let (phase, pause, resume, last) = match scene {
        "playback-copy" if view.clipboard_peek(1000.0) => (scene, 90, 99, 225),
        "playback-copy" => return Err("Clipboard feedback did not acquire the compact view".into()),
        _ => ("toggle", 0, 48, 174),
    };
    for index in 0..=last {
        let now = 1000.0 + f64::from(index) * 1000.0 / 60.0;
        if index == pause || index == resume {
            view.playback.snapshot.is_playing = index == resume;
            view.music.update(&view.playback.snapshot, now);
        }
        let frame = view.frame(now);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let name = format!("{phase}-{dpi}-{index:02}.png");
        let (score, exact) = compare_frame(&input.join(&name), &output.join(&name), &ui.surface)?;
        minimum = minimum.min(score);
        let feedback = view.music.feedback();
        writeln!(
            report,
            "{mode},{dpi},{index},{score:.6},{exact:.6},{:.8},{:.8},{:.8}",
            feedback.icon, feedback.play, feedback.check
        )?;
    }
    Ok(minimum)
}

pub fn clipboard_peek(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("clipboard-peek.csv"))?;
    writeln!(
        report,
        "language,mode,dpi,phase,frame,similarity,exact,width,height"
    )?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        for island in [false, true] {
            let layout = Layout {
                island,
                widget: false,
            };
            for dpi in [96, 120, 144] {
                minimum = minimum.min(peek_scene(directory, &mut report, (language, layout, dpi))?);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Clipboard peek similarity {minimum:.6}% below 99%").into());
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "Match the phases of CaptureMusicScene on a fixed 60 Hz clock"
)]
fn peek_scene(
    directory: &Path,
    report: &mut File,
    (language, layout, dpi): (&str, Layout, u32),
) -> Result<f64> {
    let mode = mode_name(layout);
    let group = Path::new("clipboard-peek").join(language).join(mode);
    let input = directory.join("wpf").join(&group);
    let output = directory.join("pairs").join(&group);
    let mut ui = Renderer::new(dpi, layout.island)?;
    ui.locale.set_language(language);
    let mut minimum = 100.0_f64;
    for (phase, start, last) in [
        ("idle", 0.0, 36),
        ("copied", 0.0, 126),
        ("settled", 1000.0, 126),
    ] {
        let mut view = if phase == "idle" {
            MainView::new(layout)?
        } else {
            music_view(layout, &input, false)?
        };
        if !view.clipboard_peek(start) {
            return Err("Compact clipboard feedback was not admitted".into());
        }
        for index in 0..=last {
            let frame = view.frame(start + f64::from(index) * 1000.0 / 60.0);
            ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
            let name = format!("{phase}-{dpi}-{index:02}.png");
            let (score, exact) =
                compare_frame(&input.join(&name), &output.join(&name), &ui.surface)?;
            minimum = minimum.min(score);
            writeln!(
                report,
                "{language},{mode},{dpi},{phase},{index},{score:.6},{exact:.6},{:.6},{:.6}",
                frame.width, frame.height
            )?;
        }
    }
    Ok(minimum)
}

pub fn tray_cards(directory: &Path, scene: &str) -> Result<()> {
    let mut report = File::create(directory.join(format!("{scene}.csv")))?;
    writeln!(report, "language,mode,dpi,frame,similarity,exact")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        for island in [false, true] {
            for dpi in [96, 120, 144, 192] {
                let mode = if island { "island" } else { "notch" };
                let path = Path::new(scene).join(language).join(mode);
                let input = directory.join("wpf").join(&path);
                let output = directory.join("pairs").join(&path);
                let run = if scene == "tray-dust" {
                    tray_dust_scene
                } else {
                    tray_media_scene
                };
                minimum = minimum.min(run(&input, &output, &mut report, (language, island, dpi))?);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Clipboard card similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn tray_media_scene(
    input: &Path,
    output: &Path,
    report: &mut File,
    (language, island, dpi): (&str, bool, u32),
) -> Result<f64> {
    let mode = if island { "island" } else { "notch" };
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    let mut ui = Renderer::new(dpi, island)?;
    ui.locale.set_language(language);
    view.toggle(0.0);
    view.navigate(NotchView::Secondary, 1000.0);
    view.frame(2000.0);
    load_media_cards(&mut view.tray, input, dpi)?;
    let mut time = capture_time(&input.join("date.txt"))?;
    time.wSecond = 45;
    view.navigate(NotchView::Media, 3000.0);
    let mut minimum = 100.0_f64;
    for index in 0..=42 {
        let frame = view.frame(3000.0 + f64::from(index) * 1000.0 / 60.0);
        time.wMilliseconds = index * 1000 / 60;
        ui.draw(&frame, &time, &view)?;
        let file = format!("return-{dpi}-{index:02}.png");
        let (score, exact) = compare_frame(&input.join(&file), &output.join(&file), &ui.surface)?;
        minimum = minimum.min(score);
        writeln!(
            report,
            "{language},{mode},{dpi},{index},{score:.6},{exact:.6}"
        )?;
    }
    Ok(minimum)
}

const SAMPLE_CARD: &str = "test card: 4111 1111 1111 1111";

fn load_masked_card(tray: &mut super::tray::Tray, dpi: u32) -> Result<()> {
    let sample = vnotch_core::clipboard::ClipboardCapture {
        text: SAMPLE_CARD.into(),
        source_app: "Chrome".into(),
        ..Default::default()
    };
    super::tray_store::load_fixture(tray, vec![sample], f64::from(dpi) / 96.0)?;
    tray.sync_masks(0.0, false)?;
    let mask = tray
        .masks
        .values_mut()
        .next()
        .ok_or("Missing sensitive card")?;
    mask.reset_capture_seed(0x1357_9bdf)
}

fn tray_dust_scene(
    input: &Path,
    output: &Path,
    report: &mut File,
    (language, island, dpi): (&str, bool, u32),
) -> Result<f64> {
    let mode = if island { "island" } else { "notch" };
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    let mut ui = Renderer::new(dpi, island)?;
    ui.locale.set_language(language);
    view.toggle(0.0);
    view.navigate(NotchView::Secondary, 1000.0);
    view.frame(2000.0);
    load_masked_card(&mut view.tray, dpi)?;
    let mut minimum = 100.0_f64;
    for index in 0..=60 {
        let now = (f64::from(index) * 1000.0 / 60.0).round();
        update_mask(&mut view.tray, index, now)?;
        let frame = view.frame(3000.0 + now);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let file = format!("dust-{dpi}-{index:02}.png");
        let (score, exact) = compare_frame(&input.join(&file), &output.join(&file), &ui.surface)?;
        minimum = minimum.min(score);
        writeln!(
            report,
            "{language},{mode},{dpi},{index},{score:.6},{exact:.6}"
        )?;
    }
    Ok(minimum)
}

fn update_mask(tray: &mut super::tray::Tray, index: i32, now: f64) -> Result<()> {
    use super::tray::{Hit, Modifiers};
    use super::tray_store::{Feedback, Reply};
    if matches!(index, 10 | 40) {
        let id = tray.data.page.cards[0].entry.id;
        if index == 40 {
            tray.open_menu(&Hit::Card(id), (40.0, 110.0));
        }
        let command = tray.press(Hit::Reveal(id), Modifiers::default());
        if index == 10 {
            let request = tray.request(command.ok_or("Missing reveal request")?);
            tray.receive(
                Reply {
                    version: request.version,
                    data: None,
                    feedback: Feedback::Reveal(id, zeroize::Zeroizing::new(SAMPLE_CARD.into())),
                },
                now,
            );
        }
        if tray.masks[&id].revealed() != (index == 10) {
            return Err("Incorrect clipboard masking state".into());
        }
    }
    tray.sync_masks(now, false)?;
    Ok(())
}

fn load_media_cards(tray: &mut super::tray::Tray, input: &Path, dpi: u32) -> Result<()> {
    use vnotch_core::clipboard::ClipboardCapture;
    let document = std::path::absolute(input.join("Quarterly report.pdf"))?;
    let captures = vec![
        ClipboardCapture {
            text: "Project notes".into(),
            source_app: "Chrome".into(),
            ..Default::default()
        },
        ClipboardCapture {
            text: "#16719A".into(),
            ..Default::default()
        },
        ClipboardCapture {
            file_paths: vec![document.to_string_lossy().into_owned()],
            ..Default::default()
        },
        ClipboardCapture {
            image_png: Some(fs::read(input.join("input.png"))?),
            ..Default::default()
        },
    ];
    super::tray_store::load_fixture(tray, captures, f64::from(dpi) / 96.0)?;
    let cards = &tray.data.page.cards;
    if cards.len() != 4 || tray.thumbnail(&cards[0].entry).is_none() {
        return Err("Expected four cards with a loaded image".into());
    }
    Ok(())
}

pub fn tray_approval(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("tray-approval.csv"))?;
    writeln!(report, "language,mode,dpi,count,similarity,exact")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        for island in [false, true] {
            for dpi in [96, 120, 144, 192] {
                let score = approval_scene(directory, &mut report, (language, island, dpi))?;
                minimum = minimum.min(score);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("Clipboard approval similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn sample_approval(count: usize) -> crate::tray_store::Approval {
    let paths = ["Presentation.mp4", "Report.pdf", "Audio.wav", "Photo.png"];
    let capture = vnotch_core::clipboard::ClipboardCapture {
        file_paths: paths
            .iter()
            .take(count)
            .map(|name| format!(r"C:\\Temp\{name}"))
            .collect(),
        ..Default::default()
    };
    crate::tray_store::Approval::new(Box::new(capture), 56_098_816)
}

fn approval_scene(
    directory: &Path,
    report: &mut File,
    (language, island, dpi): (&str, bool, u32),
) -> Result<f64> {
    let mode = if island { "island" } else { "notch" };
    let path = Path::new("tray-approval").join(language).join(mode);
    let input = directory.join("wpf").join(&path);
    let output = directory.join("pairs").join(&path);
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    let mut ui = Renderer::new(dpi, island)?;
    ui.locale.set_language(language);
    view.toggle(0.0);
    view.navigate(NotchView::Secondary, 1000.0);
    let mut minimum = 100.0_f64;
    for count in 1..=4 {
        view.tray.enqueue_approval(sample_approval(count), 2000.0);
        view.tray.show_approval();
        let frame = view.frame(2000.0 + f64::from(u32::try_from(count)?) * 1000.0);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let file = format!("approval-{dpi}-{count:02}.png");
        let (score, exact) = compare_frame(&input.join(&file), &output.join(&file), &ui.surface)?;
        minimum = minimum.min(score);
        writeln!(
            report,
            "{language},{mode},{dpi},{count},{score:.6},{exact:.6}"
        )?;
        view.tray.character('\u{1b}');
    }
    Ok(minimum)
}

pub fn device_notice(directory: &Path, charging: bool) -> Result<()> {
    let group = if charging {
        "charging-notice"
    } else {
        "device-notice"
    };
    let mut report = File::create(directory.join(format!("{group}.csv")))?;
    writeln!(
        report,
        "language,mode,dpi,event,frame,similarity,exact,width,sx,sy"
    )?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        for island in [false, true] {
            let layout = Layout {
                island,
                widget: false,
            };
            for dpi in [96, 120, 144] {
                let result = device_scene(directory, &mut report, (language, layout, dpi), group)?;
                minimum = minimum.min(result);
            }
        }
    }
    if minimum < 99.0 {
        return Err(format!("{group} similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn device_scene(
    directory: &Path,
    report: &mut File,
    (language, layout, dpi): (&str, Layout, u32),
    group: &str,
) -> Result<f64> {
    let mode = mode_name(layout);
    let path = Path::new(group).join(language).join(mode);
    let input = directory.join("wpf").join(&path);
    let output = directory.join("pairs").join(&path);
    let mut view = MainView::new(layout)?;
    let mut ui = Renderer::new(dpi, layout.island)?;
    ui.locale.set_language(language);
    let mut minimum = 100.0_f64;
    let charging = group == "charging-notice";
    for (connected, start) in [(true, 0.0), (false, 5000.0)] {
        let (event, shown) = if charging {
            show_power_event(&mut view, &mut ui, connected, start)?
        } else {
            show_bluetooth_event(&mut view, &mut ui, connected, start)?
        };
        if !shown {
            return Err(format!("Could not show {event} notification").into());
        }
        for index in (0..=42).chain(180..=210) {
            let frame = view.frame(start + f64::from(index) * 1000.0 / 60.0);
            ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
            let file = format!("{event}-{dpi}-{index:02}.png");
            let (score, exact) =
                compare_frame(&input.join(&file), &output.join(&file), &ui.surface)?;
            minimum = minimum.min(score);
            let (sx, sy) = frame.device.map_or((1.0, 1.0), |p| (p.sx, p.sy));
            let width = frame.width / sx;
            writeln!(
                report,
                "{language},{mode},{dpi},{event},{index},{score:.6},{exact:.6},{width:.4},{sx:.6},{sy:.6}"
            )?;
        }
    }
    Ok(minimum)
}

fn show_bluetooth_event(
    view: &mut MainView,
    ui: &mut Renderer,
    connected: bool,
    start: f64,
) -> Result<(&'static str, bool)> {
    let (event, name, icon) = if connected {
        ("connect", "Studio Headphones", 1)
    } else {
        ("disconnect", "Bluetooth Wireless Mechanical Keyboard", 3)
    };
    let device = crate::device_notice::Connection {
        name: name.into(),
        icon,
        connected,
    };
    Ok((event, ui.show_device(view, device, start)?))
}

fn show_power_event(
    view: &mut MainView,
    ui: &mut Renderer,
    connected: bool,
    start: f64,
) -> Result<(&'static str, bool)> {
    use vnotch_core::power::BatterySnapshot;
    if connected {
        view.battery.update(
            BatterySnapshot {
                has_battery: true,
                percentage: 73,
                ..Default::default()
            },
            start,
        );
    }
    let reading = BatterySnapshot {
        has_battery: true,
        percentage: if connected { 73 } else { 86 },
        is_charging: connected,
        is_plugged_in: connected,
        has_power_rate: connected,
        power_watts: if connected { 24.3 } else { 0.0 },
        ..Default::default()
    };
    let charge = view
        .battery
        .update(reading, start)
        .ok_or("Missing charging transition")?;
    let event = if connected { "plug" } else { "unplug" };
    Ok((event, ui.show_charge(view, charge, start)?))
}

#[derive(Clone, Copy, PartialEq)]
pub enum GlassSeries {
    Cpu,
    Gpu,
    Interaction,
    Transition,
    Delayed,
}

impl GlassSeries {
    fn presets(self) -> Vec<(&'static str, vnotch_core::settings::LiquidGlassConfig)> {
        use super::settings_glass::{PRESETS, load_controls, select_preset};
        // ReadGlassPresets takes one snapshot per selection before varying DPI.
        // Re-selecting Custom after Clear would snap the initial edge bend again.
        let mut settings = vnotch_core::settings::NotchSettings::default();
        load_controls(&mut settings);
        let mut presets = Vec::with_capacity(PRESETS.len());
        for (index, tag) in PRESETS.into_iter().enumerate() {
            select_preset(&mut settings, index);
            let mut config = settings.liquid_glass.clone();
            config.use_gpu_refraction = self != Self::Cpu;
            config.use_ultimate_gpu = false;
            presets.push((tag, config));
        }
        presets
    }

    fn animates(self) -> bool {
        matches!(self, Self::Transition | Self::Delayed)
    }

    fn group(self) -> &'static str {
        match self {
            Self::Cpu => "liquid-glass",
            Self::Gpu => "liquid-glass-gpu",
            Self::Interaction => "liquid-glass-interaction",
            Self::Transition => "liquid-glass-transition",
            Self::Delayed => "liquid-glass-delayed",
        }
    }
}

pub fn liquid_glass(directory: &Path, series: GlassSeries) -> Result<()> {
    let group = series.group();
    let mut report = File::create(directory.join(format!("{group}.csv")))?;
    writeln!(
        report,
        "mode,dpi,preset,scene,similarity,exact,width,height"
    )?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        let layout = Layout {
            island,
            widget: false,
        };
        minimum = minimum.min(glass_presets(directory, &mut report, layout, series)?);
    }
    if minimum < 99.0 {
        return Err(format!("Liquid Glass similarity {minimum:.6}% below 99%").into());
    }
    Ok(())
}

struct GlassComparison {
    ui: Renderer,
    pipeline: super::glass::worker::Pipeline,
    view: MainView,
    layout: Layout,
    dpi: u32,
    series: GlassSeries,
}

fn glass_presets(
    directory: &Path,
    report: &mut File,
    layout: Layout,
    series: GlassSeries,
) -> Result<f64> {
    let mut view = MainView::new(layout)?;
    "liquidglass".clone_into(&mut view.settings.notch_style);
    let presets = series.presets();
    // WPF keeps one window for each form factor. A subsequent reveal starts
    // from the hidden chrome positions left by the preceding collapse.
    let mut minimum = 100.0_f64;
    for dpi in [96, 120, 144] {
        let mut comparison = GlassComparison {
            ui: Renderer::new(dpi, layout.island)?,
            pipeline: super::glass::worker::Pipeline::default(),
            view,
            layout,
            dpi,
            series,
        };
        for &(tag, ref config) in &presets {
            if series.animates() && tag != "ultrathin" {
                continue;
            }
            tag.clone_into(&mut comparison.view.settings.liquid_glass_preset);
            comparison.view.settings.liquid_glass.clone_from(config);
            minimum = minimum.min(comparison.preset(directory, report, tag)?);
        }
        view = comparison.view;
    }
    Ok(minimum)
}

impl GlassComparison {
    fn request(&self, frame: &super::motion::Frame) -> Result<super::glass::worker::Request> {
        use super::glass::{Placement, Plan};
        let placement = Placement {
            scale: f64::from(self.dpi) / 96.0,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: self.layout.island,
        };
        let config = self.view.settings.liquid_glass.clone();
        let plan = if self.series.animates() {
            Plan::new(frame, &config, placement)?
        } else {
            // The stationary WPF fixtures supply a whole-pixel capture origin.
            let width =
                vnotch_core::platform::round_to_i32_ties_even(frame.width * placement.scale);
            let y = if placement.island {
                8.0 * placement.scale
            } else {
                0.0
            };
            let origin = (f64::from(placement.center.0 - width / 2), y);
            Plan::at_origin(frame, &config, placement, origin)?
        };
        Ok(super::glass::worker::Request {
            plan,
            config,
            interval_ms: 1000.0 / 60.0,
            expansion: super::glass::expansion(frame, &self.view),
            input: super::glass::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        })
    }

    fn preset(&mut self, directory: &Path, report: &mut File, tag: &str) -> Result<f64> {
        let dpi = self.dpi;
        let mode = mode_name(self.layout);
        let group = self.series.group();
        let input = directory.join("wpf").join(group).join(mode);
        let output = directory.join("pairs").join(group).join(mode);
        let mut minimum = 100.0_f64;
        let mut frame = self.view.frame(0.0);
        let mut request = self.request(&frame)?;
        let samples = self.glass_samples(&input, tag, &mut request)?;
        let mut source = Vec::new();
        for (scene, sample) in samples.into_iter().enumerate() {
            if self.series.animates() {
                request = self.advance_glass(&mut frame, u32::try_from(scene)?)?;
                source = glass_source(request.plan.source, 1);
            } else if scene <= 3 {
                let pattern = if scene == 3 { 1 } else { u32::try_from(scene)? };
                source = glass_source(request.plan.source, pattern);
            }
            let plan = request.plan;
            request.input = sample;
            self.draw_glass_sample(&request, &source, &frame)?;
            let name = format!("{tag}-{dpi}-{scene:02}.png");
            let (score, exact) =
                compare_frame(&input.join(&name), &output.join(&name), &self.ui.surface)?;
            minimum = minimum.min(score);
            writeln!(
                report,
                "{mode},{dpi},{tag},{scene},{score:.6},{exact:.6},{},{}",
                plan.map.notch_w, plan.map.notch_h
            )?;
        }
        Ok(minimum)
    }

    fn advance_glass(
        &mut self,
        frame: &mut super::motion::Frame,
        scene: u32,
    ) -> Result<super::glass::worker::Request> {
        let (offset, target) = if scene < 37 {
            (0.0, NotchView::Media)
        } else {
            (1000.0, NotchView::Compact)
        };
        if scene.is_multiple_of(37) {
            self.view.navigate(target, offset);
        }
        let live = self
            .view
            .frame(offset + f64::from(scene % 37) * 1000.0 / 60.0);
        // Hold the preceding submission while the layout clock advances.
        let previous = std::mem::replace(frame, live);
        if self.series == GlassSeries::Delayed && scene != 0 {
            self.request(&previous)
        } else {
            self.request(frame)
        }
    }

    fn draw_glass_sample(
        &mut self,
        request: &super::glass::worker::Request,
        source: &[u32],
        frame: &super::motion::Frame,
    ) -> Result<()> {
        // When the springs settle the worker keeps the last presented plate.
        if let Some(plate) = self.pipeline.process(request, source)? {
            self.ui.set_glass(Some(plate));
        }
        if self.series == GlassSeries::Delayed {
            self.ui.align_glass(&self.request(frame)?);
        } else {
            self.ui.align_glass(request);
        }
        self.ui.draw(frame, &SYSTEMTIME::default(), &self.view)?;
        Ok(())
    }

    fn glass_samples(
        &self,
        input: &Path,
        tag: &str,
        request: &mut super::glass::worker::Request,
    ) -> Result<Vec<super::glass::interaction::LensInput>> {
        if request.config.use_gpu_refraction != (self.series != GlassSeries::Cpu) {
            return Err(format!("Unexpected GPU mode for glass preset {tag}").into());
        }
        if self.series.animates() {
            let mut rest = super::glass::interaction::Interaction::default();
            return Ok(vec![rest.sample(0.0, false); 74]);
        }
        if self.series != GlassSeries::Interaction {
            return Ok(vec![request.input; 3]);
        }
        let mut pointer = super::glass::interaction::Interaction::default();
        let count = if tag == "ultrathin" { 168 } else { 3 };
        let key = format!("{tag},{},", self.dpi);
        let csv = fs::read_to_string(input.join("interaction.csv"))?;
        let mut rows = csv.lines().filter_map(|line| line.strip_prefix(&key));
        let mut samples = Vec::with_capacity(count);
        for index in 0..count {
            request.input = glass_pointer_step(&mut pointer, u32::try_from(index)?);
            let row = rows.next().ok_or("Missing WPF pointer sample")?;
            verify_glass_pointer(request, index, row)?;
            samples.push(request.input);
        }
        if rows.next().is_some() || pointer.animating() {
            return Err(format!(
                "Unexpected end of glass timeline for {tag} at {} DPI",
                self.dpi
            )
            .into());
        }
        Ok(samples)
    }
}

fn glass_pointer_step(
    pointer: &mut super::glass::interaction::Interaction,
    index: u32,
) -> super::glass::interaction::LensInput {
    let start = f64::from(index) * 1000.0 / 60.0;
    match index {
        4 => pointer.move_to((0.16, 0.35), false, start),
        16 => pointer.press((0.16, 0.35), start),
        20..=43 => {
            let progress = f64::from(index - 19) / 24.0;
            pointer.move_to(
                (0.16 + 0.70 * progress, 0.35 + 0.40 * progress),
                true,
                start,
            );
        }
        48 => pointer.release(true, start),
        58 => pointer.release(false, start),
        _ => {}
    }
    pointer.sample(f64::from(index + 1) * 1000.0 / 60.0, false)
}

fn verify_glass_pointer(
    request: &super::glass::worker::Request,
    index: usize,
    row: &str,
) -> Result<()> {
    let mut values = row.split(',');
    if values
        .next()
        .ok_or("Missing glass sample")?
        .parse::<usize>()?
        != index
    {
        return Err(format!("Unexpected WPF sample order at {index}").into());
    }
    let actual = super::glass::gpu::shader_frame(&request.plan, &request.config, request.input);
    for register in [22, 23, 24, 25, 28, 29] {
        let expected = values
            .next()
            .ok_or("Missing glass register")?
            .parse::<f32>()?;
        let value = actual.lens[register][0];
        if !expected.is_finite() || expected.to_bits() != value.to_bits() {
            return Err(
                format!("Glass frame {index} c{register}: WPF {expected}, native {value}").into(),
            );
        }
    }
    Ok(())
}

// Analytic inputs shared with MainViewFrameTests.GlassSample, independent of WPF output.
fn glass_source((left, top, width, height): (i32, i32, i32, i32), scene: u32) -> Vec<u32> {
    let mut pixels = Vec::new();
    for y in top..top + height {
        for col in left..left + width {
            let x = col - 960 + 512;
            let pixel = match scene {
                0 => 0xff44_6688,
                1 => u32::from_be_bytes([
                    255,
                    x.to_le_bytes()[0],
                    (x + 2 * y).to_le_bytes()[0],
                    (3 * y).to_le_bytes()[0],
                ]),
                _ if (x / 16 + y / 16) & 1 == 0 => 0xffee_b342,
                _ => 0xff16_45a2,
            };
            pixels.push(pixel);
        }
    }
    pixels
}

pub fn privacy(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("privacy.csv"))?;
    writeln!(
        report,
        "mode,dpi,frame,similarity,exact,opacity,scale,r,g,b"
    )?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        let layout = Layout {
            island,
            widget: false,
        };
        for dpi in [96, 120, 144] {
            minimum = minimum.min(privacy_scene(directory, &mut report, layout, dpi)?);
        }
    }
    if minimum < 99.0 {
        return Err(format!("Privacy similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn privacy_scene(directory: &Path, report: &mut File, layout: Layout, dpi: u32) -> Result<f64> {
    let mode = mode_name(layout);
    let input = directory.join("wpf/privacy").join(mode);
    let output = directory.join("pairs/privacy").join(mode);
    let mut view = MainView::new(layout)?;
    let mut ui = Renderer::new(dpi, layout.island)?;
    let mut minimum = 100.0_f64;
    for index in 0..=203 {
        let now = f64::from(index) * 1000.0 / 60.0;
        let state = sample_privacy(index);
        view.privacy.set(crate::privacy::color(&state, false), now);
        let frame = view.frame(now);
        ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
        let name = format!("privacy-{dpi}-{index:02}.png");
        let (score, exact) = compare_frame(&input.join(&name), &output.join(&name), &ui.surface)?;
        minimum = minimum.min(score);
        let (alpha, scale, [red, green, blue]) = frame
            .privacy
            .map_or((0.0, 0.0, [0; 3]), |dot| (dot.alpha, dot.scale, dot.color));
        writeln!(
            report,
            "{mode},{dpi},{index},{score:.6},{exact:.6},{alpha:.6},{scale:.6},{red},{green},{blue}"
        )?;
    }
    Ok(minimum)
}

fn sample_privacy(index: i32) -> vnotch_rust::sys::m05::PrivacyStateSnapshot {
    let mut snapshot = vnotch_rust::sys::m05::PrivacyStateSnapshot {
        is_enabled: true,
        location_in_use: index < 180,
        mic_signal_active: (120..180).contains(&index),
        screen_recording_active: (150..180).contains(&index),
        ..Default::default()
    };
    if (90..180).contains(&index) {
        snapshot.camera_apps.push("Camera".into());
    }
    snapshot
}

pub fn notifications(directory: &Path) -> Result<()> {
    let mut report = File::create(directory.join("notifications.csv"))?;
    writeln!(
        report,
        "language,dpi,phase,frame,similarity,exact,width,height,radius"
    )?;
    let mut minimum = 100.0_f64;
    for (language, island) in [("en", false), ("vi", true)] {
        for dpi in [96, 120, 144] {
            let result = compare_notification(directory, &mut report, (language, island), dpi)?;
            minimum = minimum.min(result);
        }
    }
    if minimum < 99.0 {
        return Err(format!("Notification similarity {minimum:.4}% below 99%").into());
    }
    Ok(())
}

fn notification_scene(language: &str, island: bool, dpi: u32) -> Result<(MainView, Renderer)> {
    let data = vnotch_core::settings::NotchSettings {
        language: language.into(),
        enable_dynamic_island_mode: island,
        show_system_notifications: true,
        auto_dismiss_notifications: island,
        notification_duration: 15000,
        ..Default::default()
    };

    let mut ui = Renderer::new(dpi, island)?;
    let mut view = MainView::new(Layout {
        island,
        widget: true,
    })?;
    view.load_settings(&data);
    ui.configure(&data);
    let message = sample_notification(island);
    if !ui.notify(&mut view, &message, 0.0)? {
        return Err("Notification blocked by preview".into());
    }
    Ok((view, ui))
}

fn sample_notification(island: bool) -> vnotch_rust::sys::m05::AppNotificationEventPayload {
    vnotch_rust::sys::m05::AppNotificationEventPayload {
        normalized_app: "Studio".into(),
        normalized_title: if island { "tin mới" } else { "new message" }.into(),
        normalized_body: if island {
            "bạn có lịch hẹn lúc 10 giờ."
        } else {
            "your meeting starts in five minutes."
        }
        .into(),
        ..Default::default()
    }
}

fn compare_notification(
    directory: &Path,
    report: &mut File,
    (language, island): (&str, bool),
    dpi: u32,
) -> Result<f64> {
    let mut minimum = 100.0_f64;
    let (mut view, mut ui) = notification_scene(language, island, dpi)?;
    let path = directory.join("wpf/notifications").join(language);
    let dest = directory.join("pairs/notifications").join(language);
    for (phase, offset, last) in [("enter", 0.0, 45), ("exit", 1000.0, 19)] {
        if phase == "exit" {
            view.notification
                .as_mut()
                .ok_or("Notification expired early")?
                .dismiss(offset, 0);
        }
        for index in 0..=last {
            let frame = view.frame(offset + f64::from(index) * 1000.0 / 60.0);
            ui.draw(&frame, &SYSTEMTIME::default(), &view)?;
            let name = format!("{phase}-{dpi}-{index:02}.png");
            let (score, exact) = compare_frame(&path.join(&name), &dest.join(&name), &ui.surface)?;
            minimum = minimum.min(score);
            writeln!(
                report,
                "{language},{dpi},{phase},{index},{score:.6},{exact:.6},{:.6},{:.6},{:.6}",
                frame.width, frame.height, frame.radius
            )?;
        }
    }
    Ok(minimum)
}

fn capture_time(path: &Path) -> Result<SYSTEMTIME> {
    let date = fs::read_to_string(path)?;
    let fields = date
        .trim()
        .split('-')
        .map(str::parse::<u16>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [year, month, day, weekday] = fields[..] else {
        return Err("Invalid reference date".into());
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || weekday > 6 {
        return Err("Invalid calendar fields in reference date".into());
    }
    Ok(SYSTEMTIME {
        wYear: year,
        wDayOfWeek: weekday,
        wMonth: month,
        wDay: day,
        wHour: 10,
        wMinute: 8,
        ..SYSTEMTIME::default()
    })
}

fn mode_name(layout: Layout) -> &'static str {
    match (layout.island, layout.widget) {
        (false, false) => "notch",
        (false, true) => "default-notch",
        (true, false) => "island",
        (true, true) => "default-island",
    }
}

fn compare_frame(source: &Path, dest: &Path, actual: &RgbaImage) -> Result<(f64, f64)> {
    let reference = crate::frame_batch::open(source)
        .map_err(|e| io::Error::other(format!("{}: {e}", source.display())))?
        .into_rgba8();
    // The smaller original viewports are centered on the same physical pixel.
    let dpi = actual.width() * 96 / super::render::WIDTH;
    let valid = [(544, 192), (664, 416), (784, 416), (984, 312), (584, 368)]
        .iter()
        .any(|(w, h)| reference.dimensions() == (w * dpi / 96, h * dpi / 96));
    let cropped;
    let actual =
        if valid && reference.width() <= actual.width() && reference.height() <= actual.height() {
            cropped = image::imageops::crop_imm(
                actual,
                (actual.width() - reference.width()) / 2,
                0,
                reference.width(),
                reference.height(),
            )
            .to_image();
            &cropped
        } else {
            return Err(format!("Unexpected frame dimensions: {}", source.display()).into());
        };
    let scores = measure(&reference, actual)
        .ok_or_else(|| io::Error::other(format!("Invalid image pair: {}", source.display())))?;
    save_pair(&reference, actual, dest)?;
    Ok(scores)
}

struct Capture<'a> {
    directory: &'a Path,
    report: &'a mut File,
    benchmark: bool,
    dpi: u32,
    name: &'static str,
    renderer: Renderer,
    view: MainView,
    time: SYSTEMTIME,
}

fn cover_pattern(input: &Path) -> Result<RgbaImage> {
    let mut pattern =
        RgbaImage::from_raw(320, 240, fs::read(input)?).ok_or("Invalid cover fixture")?;
    for pixel in pattern.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(pattern)
}

impl Capture<'_> {
    fn control_sequence(&mut self, reference: &str) -> Result<f64> {
        let mut minimum = 100.0_f64;
        let name = self.name;
        self.view.settings.enable_dynamic_island_mode = self.view.island;
        self.view.navigate(NotchView::Media, 0.0);
        self.view.frame(1000.0);
        let mut offsets = reference.lines().skip(1);
        for (phase, second) in [("drag", 1), ("cancel", 2), ("reorder", 3), ("drop", 4)] {
            self.control_input(phase, f64::from(second) * 1000.0)?;
            for index in 0..=24 {
                let now = f64::from(second) * 1000.0 + f64::from(index) * 1000.0 / 60.0;
                let pose = self.view.controls.pose(now);
                let mut fields = offsets.next().ok_or("Missing drag sample")?.split(',');
                let key = index.to_string();
                if fields.next() != Some(phase) || fields.next() != Some(key.as_str()) {
                    return Err("Unexpected drag sample".into());
                }
                for (id, offset) in pose.dx.iter().enumerate() {
                    let expected: f64 = fields.next().ok_or("Missing control offset")?.parse()?;
                    if !expected.is_finite() || (offset - expected).abs() > 0.01 {
                        return Err(format!(
                            "{name} {phase} {index} control {id}: {offset} vs {expected}"
                        )
                        .into());
                    }
                }
            }
            minimum = minimum.min(self.phase(phase, second, 24)?);
        }

        Ok(minimum)
    }

    fn battery_sequence(&mut self, source: &Path) -> Result<f64> {
        use vnotch_core::power::BatterySnapshot;
        let reference = fs::read_to_string(source.join("battery.csv"))?;
        let mut rows = reference.lines().skip(1);
        let mut minimum = 100.0_f64;
        self.view.settings.show_battery_percentage = true;
        for (index, percentage) in (0_u16..).zip([18, 73, 100, -1]) {
            let phase = format!("battery{index}");
            let second = 5 + index;
            let start = f64::from(second) * 1000.0;
            let reading = BatterySnapshot {
                percentage,
                has_battery: percentage >= 0,
                is_charging: index == 1,
                is_plugged_in: matches!(index, 1 | 2),
                ..Default::default()
            };
            self.view.battery.update(reading, start);
            for i in 0..=24 {
                let now = start + f64::from(i) * 1000.0 / 60.0;
                let pose = self.view.battery.pose(true, now);
                let row = rows.next().ok_or("Missing battery reference")?;
                Self::check_battery_row(row, (&phase, i), pose)?;
            }
            minimum = minimum.min(self.phase(&phase, second, 24)?);
        }
        Ok(minimum)
    }

    fn check_battery_row(
        row: &str,
        (phase, i): (&str, u16),
        pose: crate::battery::Pose,
    ) -> Result<()> {
        let fields: Vec<_> = row.split(',').collect();
        if fields.len() != 5
            || fields[0] != phase
            || fields[1] != i.to_string()
            || (fields[2].parse::<f64>()? - 38.0 - pose.extra()).abs() > 0.01
            || (fields[4].parse::<f64>()? - pose.fill).abs() > 0.0001
        {
            let got_w = 38.0 + pose.extra();
            return Err(format!(
                "Mismatched battery geometry at {phase} frame {i}: w={got_w:.4} vs {}, fill={:.6} vs {}",
                fields.get(2).copied().unwrap_or("?"),
                pose.fill,
                fields.get(4).copied().unwrap_or("?"),
            )
            .into());
        }
        Ok(())
    }

    fn control_input(&mut self, phase: &str, now: f64) -> Result<()> {
        use crate::control_center::Release;
        let view = &mut self.view;
        let frame = view.frame(now);
        let slots = crate::settings_editor::control_offsets(&view.settings);
        let battery = frame.width - slots[1].ok_or("Battery hidden")?;
        let settings = frame.width - slots[4].ok_or("Settings hidden")?;
        let controls = &mut view.controls;
        match phase {
            "drag" | "reorder" => {
                let points = [(settings, -10000.0), (battery, 76.0)];
                let (x, delta) = points[usize::from(phase == "reorder")];
                if !controls.press(&view.settings, &frame, (x, 14.0 + frame.status_y)) {
                    return Err("Control missed its drag slot".into());
                }
                controls.move_to(x + delta, now);
            }
            "cancel" => {
                if controls.release(&view.settings, now, None) != Release::Cancel {
                    return Err("Lost capture committed the drag".into());
                }
            }
            "drop" => {
                let Release::Moved(order) =
                    controls.release(&view.settings, now, Some(battery + 76.0))
                else {
                    return Err("Battery reorder failed".into());
                };
                view.settings.control_center_order = order;
                self.renderer.configure(&view.settings);
            }
            _ => return Err("Invalid drag phase".into()),
        }
        Ok(())
    }

    fn switch_cover(&mut self, now: f64) -> Result<()> {
        let input = self
            .directory
            .join("wpf")
            .join(self.name)
            .join("camera-input.bgra");
        let pattern = cover_pattern(&input)?;
        let cover = &mut self.view.playback.artwork;
        for (x, y) in [(0, 80), (160, 0)] {
            let image = image::imageops::crop_imm(&pattern, x, y, 160, 160).to_image();
            cover.receive(0, Some(image), now);
        }
        Ok(())
    }

    fn begin(&mut self, phase: &str, second: u16, target: NotchView) -> Result<()> {
        let now = f64::from(second) * 1000.0;
        if phase == "cover" {
            return self.switch_cover(now);
        }
        if phase == "preview" {
            let input = self
                .directory
                .join("wpf")
                .join(self.name)
                .join("camera-input.bgra");
            self.view.camera.sample(fs::read(input)?, (320, 240), now)?;
            return Ok(());
        }
        if phase == "stop" {
            self.view.camera.stop(now);
            return Ok(());
        }
        if phase == "cards" {
            self.view.tray.data = sample_cards();
        }
        if phase == "mixer" {
            self.view.mixer.update(sample_mixer(), now - 1000.0);
        }
        if matches!(phase, "fold" | "unfold") {
            self.view.mixer.press((50.0, 49.0), now);
        } else {
            self.view.navigate(target, now);
        }
        Ok(())
    }

    fn phase(&mut self, phase: &str, second: u16, last: u16) -> Result<f64> {
        let name = self.name;
        let dpi = self.dpi;
        let source_dir = self.directory.join("wpf").join(name);
        let pairs = self.directory.join("pairs").join(name);
        let start = f64::from(second) * 1000.0;
        self.time.wMinute = 8 + (42 + second) / 60;
        self.time.wSecond = (42 + second) % 60;
        let mut minimum = 100.0_f64;
        for index in 0..=last {
            let elapsed = f64::from(index) * 1000.0 / 60.0;
            self.view.camera.poll(start + elapsed);
            let frame = self.view.frame(start + elapsed);
            self.time.wMilliseconds = index * 1000 / 60;
            let stamp = Instant::now();
            self.renderer.draw(&frame, &self.time, &self.view)?;
            let render_us = stamp.elapsed().as_secs_f64() * 1_000_000.0;
            if self.benchmark {
                writeln!(self.report, "{name},{dpi},{phase},{index},{render_us:.2}")?;
                continue;
            }
            let file = format!("{phase}-{dpi}-{index:02}.png");
            let (score, exact) = compare_frame(
                &source_dir.join(&file),
                &pairs.join(file),
                &self.renderer.surface,
            )?;
            minimum = minimum.min(score);
            writeln!(
                self.report,
                "{name},{dpi},{phase},{index},{elapsed:.4},{score:.6},{exact:.6},{:.6},{:.6},{:.6},{render_us:.0}",
                frame.width, frame.height, frame.radius
            )?;
        }
        Ok(minimum)
    }
}

// Match the input preferences of the WPF process without reading or modifying
// the user's settings during offline comparison.
fn reference_timer(directory: &Path) -> Result<Timer> {
    let mut timer = Timer::default();
    let text = fs::read_to_string(directory.join("noise.txt"))?;
    let mut fields = text.trim().split(',');
    let volume: f32 = fields.next().ok_or("Missing volume")?.parse()?;
    let muted = fields
        .next()
        .ok_or("Missing mute state")?
        .to_ascii_lowercase()
        .parse()?;
    let sync = fields
        .next()
        .ok_or("Missing sync state")?
        .to_ascii_lowercase()
        .parse()?;
    if !(0.0..=1.0).contains(&volume) || fields.next().is_some() {
        return Err("Invalid reference noise preferences".into());
    }
    timer.noise.volume = volume;
    timer.noise.muted = muted;
    timer.noise.sync_with_timer = sync;
    Ok(timer)
}

// Same public inputs as MainWindowAudioMixerTests.Snapshot(2).
pub fn sample_mixer() -> vnotch_core::audio::mixer::AudioMixerSnapshot {
    use vnotch_core::audio::mixer::{AudioDeviceInfo, AudioMixerSnapshot, AudioSessionInfo};
    let device = |id: &str, name: &str| AudioDeviceInfo {
        id: id.into(),
        friendly_name: name.into(),
        is_default: true,
    };
    let sessions = [1, 2, 0].map(|pid| AudioSessionInfo {
        process_id: pid,
        display_name: format!("Application {pid}"),
        raw_identifier: String::new(),
        exe_path: None,
        volume: if pid == 1 { 0.3 } else { 0.7 },
        is_muted: pid == 2,
        is_system_sounds: pid == 0,
    });
    AudioMixerSnapshot {
        output: vec![device("output", "Speakers test")],
        input: vec![device("input", "Microphone test")],
        master: 0.6,
        capture: 0.4,
        sessions: sessions.into(),
    }
}

pub fn sample_cards() -> super::tray_store::Snapshot {
    use vnotch_core::clipboard::{ClipboardEntry, ClipboardSearchCard, EntryId};
    let mut data = super::tray_store::Snapshot::default();
    for (id, text) in [(1, "Meeting at noon"), (2, "Project notes")] {
        let entry = ClipboardEntry {
            id: EntryId([id; 16]),
            preview: text.into(),
            byte_size: i64::try_from(text.len()).unwrap_or_default(),
            ..Default::default()
        };
        data.clearable.push(entry.id);
        data.page.cards.push(ClipboardSearchCard {
            entry,
            ..Default::default()
        });
    }
    data.page.category_counts = ["All", "Text", "Work"].map(|name| (name.into(), 2)).into();
    data
}

const PHASES: [(&str, u16, NotchView, u16); 19] = [
    ("open", 0, NotchView::Media, 36),
    ("close", 1, NotchView::Compact, 36),
    ("timer", 3, NotchView::Timer, 42),
    ("home", 4, NotchView::Media, 42),
    ("mixer", 5, NotchView::AudioMixer, 42),
    ("fold", 6, NotchView::AudioMixer, 20),
    ("unfold", 7, NotchView::AudioMixer, 20),
    ("back", 8, NotchView::Media, 42),
    ("tray", 9, NotchView::Secondary, 42),
    ("exit", 10, NotchView::Media, 42),
    ("cards", 11, NotchView::Secondary, 42),
    ("return", 12, NotchView::Media, 42),
    ("camera", 13, NotchView::Camera, 42),
    ("preview", 14, NotchView::Camera, 42),
    ("stop", 15, NotchView::Camera, 42),
    ("leave", 16, NotchView::Media, 42),
    ("usage", 17, NotchView::AiUsage, 42),
    ("dismiss", 18, NotchView::Media, 42),
    ("cover", 19, NotchView::Media, 54),
];

fn sequence(
    directory: &Path,
    dpi: u32,
    layout: Layout,
    (report, benchmark): (&mut File, bool),
) -> Result<f64> {
    let name = mode_name(layout);
    let source_dir = directory.join("wpf").join(name);
    let time = if layout.widget {
        capture_time(&source_dir.join("date.txt"))?
    } else {
        SYSTEMTIME::default()
    };
    let mut capture = Capture {
        directory,
        report,
        benchmark,
        dpi,
        name,
        renderer: Renderer::new(dpi, layout.island)?,
        view: MainView::new(layout)?,
        time,
    };
    let mut minimum = 100.0_f64;
    if layout.widget {
        capture.view.timer = reference_timer(&source_dir)?;
    }
    for (phase, second, target, last) in PHASES {
        if second == 3 {
            if !layout.widget {
                break;
            }
            capture.view.navigate(NotchView::Media, 2000.0);
        }
        capture.begin(phase, second, target)?;
        minimum = minimum.min(capture.phase(phase, second, last)?);
    }
    Ok(minimum)
}

const FRAME_HEADER: &str = "mode,dpi,phase,frame,ms,similarity,exact,width,height,radius,render_us";

pub fn run(directory: &Path, benchmark: bool) -> Result<()> {
    let (file, header) = if benchmark {
        ("render.csv", "mode,dpi,phase,frame,render_us")
    } else {
        ("frames.csv", FRAME_HEADER)
    };
    let mut report = File::create(directory.join(file))?;
    writeln!(report, "{header}")?;
    let mut minimum = 100.0_f64;
    for island in [false, true] {
        for widget in [false, true] {
            for dpi in [96, 120, 144] {
                minimum = minimum.min(sequence(
                    directory,
                    dpi,
                    Layout { island, widget },
                    (&mut report, benchmark),
                )?);
            }
        }
    }
    if minimum < 99.0 {
        return Err(
            io::Error::other(format!("Minimum similarity {minimum:.4}% is below 99%")).into(),
        );
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "Run and report the complete language, DPI and settings page matrix"
)]
pub fn settings_glass(directory: &Path) -> Result<()> {
    use super::settings_editor::{Action, Choice, Editor, Section};
    use super::settings_glass::PRESETS;
    use vnotch_core::settings::LiquidGlassConfig;

    let group = "settings-glass";
    let mut output = File::create(directory.join(format!("{group}.csv")))?;
    writeln!(
        output,
        "language,preset,index,dpi,similarity,exact,offset,extent,viewport,layout_delta,config_match"
    )?;
    let mut minimum = 100.0_f64;
    let mut worst_layout = 0.0_f64;
    let mut differences = 0;
    for language in ["en", "vi"] {
        let data = settings_fixture(language, false);
        let dest = directory.join("pairs").join(group).join(language);
        let source = directory.join("wpf").join(group).join(language);
        let layout = fs::read_to_string(source.join("scroll.csv"))?;
        let rows: Vec<_> = layout.lines().skip(1).collect();
        if rows.len() != PRESETS.len() * 6 {
            return Err(io::Error::other("Incomplete WPF glass measurements").into());
        }
        for dpi in [96, 120, 144] {
            let mut ui = super::settings_view::SettingsView::new(dpi)?;
            let mut editor = Editor::new(&data, Section::Skins);
            editor.edit(Action::Select(Choice::Skin, 1), 0.0);
            ui.begin_entrance();
            ui.complete_entrance(true);
            ui.advance_shadow(0.180, data.enable_shadow);
            // The first WPF screenshot is taken as soon as its 180 ms shadow
            // finishes. The 350 ms notice keeps moving during subsequent captures.
            for (position, tag) in PRESETS.into_iter().enumerate() {
                editor.edit(Action::Select(Choice::GlassPreset, position), 0.0);
                let config: LiquidGlassConfig =
                    serde_json::from_slice(&fs::read(source.join(format!("{tag}.json")))?)?;
                let matches =
                    editor.data.liquid_glass_preset == tag && editor.data.liquid_glass == config;
                if !matches {
                    differences += 1;
                    let actual = serde_json::to_value(&editor.data.liquid_glass)?;
                    let expected = serde_json::to_value(&config)?;
                    for (key, value) in
                        expected.as_object().ok_or("Expected glass config object")?
                    {
                        if actual.get(key) != Some(value) {
                            crate::media::report(format_args!(
                                "{language}/{tag}: {key} expected {value}, got {}",
                                actual[key]
                            ));
                        }
                    }
                }
                for (index, offset) in [0.0, 400.0, 800.0, 1200.0, 1600.0, f64::INFINITY]
                    .into_iter()
                    .enumerate()
                {
                    editor.scroll = offset.min(ui.max_scroll);
                    ui.advance_notice(0.180);
                    ui.draw(&editor)?;
                    let viewport = ui.viewport_height(&editor);
                    let extent = viewport + ui.max_scroll;
                    let mut row = rows[position * 6 + index].split(',');
                    if row.next() != Some(tag)
                        || row.next().ok_or("Missing scroll index")?.parse::<usize>()? != index
                    {
                        return Err(io::Error::other("Unexpected WPF glass row").into());
                    }
                    let mut delta = 0.0_f64;
                    for dimension in [editor.scroll, extent, viewport] {
                        let expected = row.next().ok_or("Missing scroll value")?.parse::<f64>()?;
                        if !expected.is_finite() || !dimension.is_finite() {
                            return Err(io::Error::other("Non-finite scroll value").into());
                        }
                        delta = delta.max((expected - dimension).abs());
                    }
                    let file = format!("{tag}-{index}-{dpi}.png");
                    let reference = crate::frame_batch::open(source.join(&file))?.into_rgba8();
                    let (score, exact) = measure(&reference, &ui.image).ok_or_else(|| {
                        io::Error::other(format!("Invalid native glass frame: {file}"))
                    })?;
                    save_pair(&reference, &ui.image, &dest.join(file))?;
                    writeln!(
                        output,
                        "{language},{tag},{index},{dpi},{score:.6},{exact:.6},{:.6},{extent:.6},{viewport:.6},{delta:.6},{matches}",
                        editor.scroll
                    )?;
                    minimum = minimum.min(score);
                    worst_layout = worst_layout.max(delta);
                }
            }
        }
    }
    if minimum < 99.0 || worst_layout > 0.001 || differences != 0 {
        return Err(io::Error::other(format!(
            "Glass minimum {minimum:.6}%, layout delta {worst_layout:.6} DIP, {differences} preset mismatches"
        )).into());
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "Run and report the complete language, DPI and settings page matrix"
)]
pub fn settings_search(directory: &Path, settled: bool) -> Result<()> {
    use super::settings_editor::{Editor, Section};
    let group = if settled {
        "settings-search-settled"
    } else {
        "settings-search"
    };
    let mut output = File::create(directory.join(format!("{group}.csv")))?;
    writeln!(output, "language,case,dpi,similarity,exact,scroll_extent")?;
    let mut minimum = 100.0_f64;
    for language in ["en", "vi"] {
        let data = settings_fixture(language, false);
        let dest = directory.join("pairs").join(group).join(language);
        for dpi in [96, 120, 144] {
            let mut ui = super::settings_view::SettingsView::new(dpi)?;
            let mut editor = Editor::new(&data, Section::Appearance);
            ui.begin_entrance();
            if settled {
                ui.complete_entrance(true);
                ui.advance_shadow(0.180, data.enable_shadow);
                ui.advance_notice(0.350);
            }
            for (name, query) in [
                ("Island", "Dynamic Island"),
                (
                    "Clipboard",
                    if language == "vi" {
                        "bo nho tam"
                    } else {
                        "clipboard"
                    },
                ),
                (
                    "Language",
                    if language == "vi" {
                        "ngon ngu"
                    } else {
                        "language"
                    },
                ),
                ("Bluetooth", "bluetooth"),
                ("Missing", "qxz913tt"),
            ] {
                let file = format!("{name}-{dpi}.png");
                let path = directory.join("wpf").join(group).join(language).join(&file);
                let reference = crate::frame_batch::open(&path)?.into_rgba8();
                query.clone_into(&mut editor.input.query);
                ui.draw(&editor)?;
                let (score, exact) = measure(&reference, &ui.image).ok_or_else(|| {
                    io::Error::other(format!("Invalid native frame: {}", path.display()))
                })?;
                save_pair(&reference, &ui.image, &dest.join(file))?;
                writeln!(
                    output,
                    "{language},{name},{dpi},{score:.6},{exact:.6},{:.4}",
                    ui.max_scroll
                )?;
                minimum = minimum.min(score);
            }
        }
    }
    if minimum < 99.0 {
        return Err(io::Error::other(format!(
            "Minimum search similarity {minimum:.6}% is below 99%"
        ))
        .into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Requires the WPF MainViewFrameTests.CaptureSettingsSwitch captures"]
fn compare_settings_switch() -> Result<()> {
    use super::settings_editor::{Editor, Section};
    let output = std::env::var_os("VNOTCH_MAINVIEW_FRAMES").ok_or("Missing WPF settings frames")?;
    let root = Path::new(&output).join("settings-switch");
    let mut trace = File::create(root.join("native.csv"))?;
    writeln!(trace, "language,dpi,phase,frame,similarity,exact")?;
    let mut failed = 0;
    for language in ["en", "vi"] {
        let folder = root.join(language);
        let pairs = folder.join("pairs");
        for dpi in [96, 120, 144] {
            let mut editor = Editor::new(&settings_fixture(language, false), Section::Appearance);
            let mut view = crate::settings_view::SettingsView::new(dpi)?;
            view.draw(&editor)?;
            for (phase, last) in [("on", 16), ("off", 16), ("partial", 5), ("reverse", 16)] {
                editor.data.enable_notch_border = !editor.data.enable_notch_border;
                view.draw(&editor)?;
                for frame in 0..=last {
                    if frame > 0 {
                        view.advance_page(&editor, 1.0 / 60.0)?;
                    }
                    let name = format!("{phase}-{frame:02}-{dpi}.png");
                    let reference = crate::frame_batch::open(folder.join(&name))?.into_rgba8();
                    let (score, exact) = measure(&reference, &view.image).ok_or_else(|| {
                        format!("Invalid Settings switch frame {language}/{name}")
                    })?;
                    writeln!(
                        trace,
                        "{language},{dpi},{phase},{frame},{score:.8},{exact:.6}"
                    )?;
                    if score < 99.0 {
                        failed += 1;
                        save_pair(&reference, &view.image, &pairs.join(name))?;
                    }
                }
            }
        }
    }
    assert_eq!(failed, 0, "Settings switch frames below 99%");
    Ok(())
}

// Auxiliary captures use the same bounded batch and metric as MainView.
// Keep setup in preview mode and feed changelog from the same two local releases.
#[cfg(test)]
mod auxiliary {
    use super::{File, Path, Result, RgbaImage, Write, measure, save_pair};
    use crate::changelog::{History, HistoryView};
    use crate::dialogs::{Confirmation, DialogView, Icon, Options};
    use crate::settings_view::dialog_palette;
    use crate::setup::{Control, SetupView, Wizard};
    use crate::update::ProgressView;
    use std::time::Duration;
    use vnotch_core::i18n::LocaleService;

    const STEP: f64 = 1.0 / 60.0;

    struct Series<'a> {
        folder: &'a Path,
        locale: &'a LocaleService,
        dpi: u32,
        trace: &'a mut File,
        failed: usize,
        translation: bool,
    }

    impl Series<'_> {
        fn captured_fps(&self, phase: &str) -> Result<u32> {
            let path = self.folder.join(format!("{phase}-fps.txt"));
            let fps = std::fs::read_to_string(&path)?.trim().parse::<u32>()?;
            if !(24..=550).contains(&fps) {
                return Err(format!("Invalid WPF animation rate in {}", path.display()).into());
            }
            Ok(fps)
        }

        fn record(&mut self, phase: &str, frame: u32, image: &RgbaImage) -> Result<()> {
            let name = if self.translation {
                format!(
                    "{}-{}-{phase}-{frame}.png",
                    self.locale.current_language(),
                    self.dpi
                )
            } else {
                format!("{phase}-{}-{frame:02}.png", self.dpi)
            };
            let reference = crate::frame_batch::open(self.folder.join(&name))?.into_rgba8();
            let score = measure(&reference, image);
            // As in taskbar_entrance, a fully transparent endpoint has no
            // alpha weight. Verify all four channels, including invisible RGB.
            let empty = self.translation
                && matches!((phase, frame), ("enter", 0) | ("exit", 9))
                && &reference == image
                && image.as_raw().iter().all(|&b| b == 0);
            let (similarity, exact) = score.unwrap_or_default();
            writeln!(
                self.trace,
                "{},{},{phase},{frame},{similarity:.8},{exact:.6},{},{},{},{},{},{empty}",
                self.locale.current_language(),
                self.dpi,
                reference.width(),
                reference.height(),
                image.width(),
                image.height(),
                score.is_some()
            )?;
            if !empty && similarity < 99.0 {
                self.failed += 1;
                if reference.dimensions() == image.dimensions() {
                    save_pair(&reference, image, &self.folder.join("pairs").join(name))?;
                }
            }
            Ok(())
        }

        fn popup(&mut self, content: bool) -> Result<()> {
            use crate::translation_models::{
                backend::{Answer, Input},
                view::{Panel, Pose, View},
            };
            let data = vnotch_core::settings::NotchSettings {
                language: self.locale.current_language(),
                translation_source_language: "en".into(),
                translation_target_language: "vi".into(),
                enable_shadow: true,
                ..Default::default()
            };
            let mut panel = Panel {
                input: Input::text("Hello, world!"),
                expand_time: 1.0,
                reveal_time: 1.0,
                ..Panel::default()
            };
            let mut view = View::new(self.dpi)?;
            let limits = (536.0, 900.0);
            panel.status(self.locale, "translation.working");
            view.draw(&panel, (&data, self.locale), limits)?;
            if content {
                // TranslationWindow::finish transitions from a settled status row.
                panel.height_from = Some(view.layout.heights);
                panel.activity.busy = false;
                panel.status.clear();
                panel.reveal("Xin chào, thế giới!".into(), 0.0, true);
                panel.answer = Some(Answer::new(panel.output.clone(), "en", "vi"));
                for frame in 0..=14 {
                    let elapsed = f64::from(frame) * STEP;
                    panel.resize_time = elapsed;
                    panel.reveal_time = elapsed;
                    view.draw(&panel, (&data, self.locale), limits)?;
                    self.record("content", frame, &view.image)?;
                }
                return Ok(());
            }
            for frame in 0..=16 {
                let pose = Pose::enter(f64::from(frame) * STEP / 0.260);
                self.record("enter", frame, &view.presented(pose))?;
            }
            panel.output = "Xin chào".into();
            view.draw(&panel, (&data, self.locale), limits)?;
            self.record("preview", 0, &view.image)?;
            panel.status(self.locale, "translation.modelMissing");
            view.draw(&panel, (&data, self.locale), limits)?;
            self.record("missing", 0, &view.image)?;
            panel.status.clear();
            panel.activity.manage = false;
            panel.output = "Xin chào, thế giới!".into();
            panel.answer = Some(Answer::new(panel.output.clone(), "en", "vi"));
            view.draw(&panel, (&data, self.locale), limits)?;
            self.record("result", 0, &view.image)?;
            for frame in 0..=9 {
                let pose = Pose::enter(1.0).exit(f64::from(frame) * STEP / 0.140);
                self.record("exit", frame, &view.presented(pose))?;
            }
            Ok(())
        }

        fn update(&mut self) -> Result<()> {
            let mut view = ProgressView::new(self.dpi, self.locale)?;
            let busy = self.locale.get("update.preparing");
            for frame in 0..70 {
                view.draw(&busy, None, f64::from(frame) * STEP)?;
                self.record("busy", frame, &view.image)?;
            }
            for percent in [0, 1, 25, 50, 99, 100] {
                let text = self
                    .locale
                    .get("update.downloadingPercent")
                    .replace("{0}", &percent.to_string());
                view.draw(&text, Some(f64::from(percent)), 0.0)?;
                self.record("download", percent, &view.image)?;
            }
            Ok(())
        }

        fn confirmations(&mut self) -> Result<()> {
            for icon in [
                Icon::Warning,
                Icon::Trash,
                Icon::Error,
                Icon::Info,
                Icon::Question,
            ] {
                let mut options = Options {
                    icon,
                    danger: icon == Icon::Warning,
                    ..Default::default()
                };
                if icon == Icon::Info {
                    options.detail = "https://github.com/w0otdev/V-Notch".into();
                    options.badge = "V-Notch".into();
                }
                let phase = format!("{icon:?}");
                let mut dialog = Confirmation::new(
                    self.locale,
                    &self.locale.get("settings.reset.confirm"),
                    options,
                    false,
                )
                .with_fps(self.captured_fps(&phase)?);
                let mut view = DialogView::new(self.dpi, &dialog, dialog_palette("default"))?;
                for frame in 1..=18 {
                    dialog.advance(STEP);
                    view.draw(&dialog)?;
                    self.record(&phase, frame, &view.image)?;
                }
                dialog.close(false);
                let close = format!("{phase}Close");
                for frame in 0..=9 {
                    view.draw(&dialog)?;
                    self.record(&close, frame, &view.image)?;
                    dialog.advance(STEP);
                }
            }
            Ok(())
        }

        fn setup(&mut self) -> Result<()> {
            let language = self.locale.current_language();
            let path = self.folder.join("fixture").to_string_lossy().into_owned();
            let fps = self.captured_fps("setup")?;
            let mut wizard = Wizard::preview(&language, path.clone(), 0);
            wizard.set_fps(fps);
            let mut view = SetupView::new(self.dpi, 800.0, 620.0)?;
            for frame in 1..=37 {
                wizard.advance(STEP);
                view.draw(&mut wizard)?;
                self.record("entrance", frame, &view.image)?;
            }
            wizard.advance(STEP);
            view.draw(&mut wizard)?;
            self.record("setup", 0, &view.image)?;
            wizard.press(Control::Next);
            for frame in 1..=62 {
                wizard.advance(STEP);
                view.draw(&mut wizard)?;
                self.record("welcome", frame, &view.image)?;
            }
            for step in 1..=7 {
                let mut page = Wizard::preview(&language, path.clone(), step);
                page.set_fps(fps);
                page.advance(f64::from(38 + 63 * u32::from(step)) * STEP);
                view.draw(&mut page)?;
                self.record("setup", u32::from(step), &view.image)?;
            }
            Ok(())
        }

        fn history(&mut self) -> Result<()> {
            let mut history = History::default();
            history.show("1.0.0", false);
            let releases = vnotch_core::updater::parse_github_releases_json(
                br###"[{"tag_name":"v2.0.0","body":"## Changes\n\n- **Fixed** with *care* and `code`\n- [Read more](https://example.com)"},{"tag_name":"v1.0.0","body":""}]"###,
            )?;
            history.merge(releases, (1, false), self.locale);
            history.select(0);
            // The native host includes the Settings back button and its margin
            // above the 652 × 500 ChangelogView captured by CaptureHistory.
            let mut view = HistoryView::new(self.dpi, 652.0, 544.0)?;
            let offset = 44 * self.dpi / 96;
            let content = |view: &HistoryView| {
                image::imageops::crop_imm(
                    &view.image,
                    0,
                    offset,
                    view.image.width(),
                    view.image.height() - offset,
                )
                .to_image()
            };
            let accent = dialog_palette("default")[0];
            view.draw(
                &mut history,
                (self.locale, accent),
                (Duration::ZERO, 0.0, true),
            )?;
            self.record("history", 0, &content(&view))?;
            assert!(history.select(1));
            for frame in 1..=26 {
                let elapsed = Duration::from_secs_f64(f64::from(frame) * STEP);
                view.draw(&mut history, (self.locale, accent), (elapsed, STEP, true))?;
                self.record("history", frame, &content(&view))?;
            }
            Ok(())
        }
    }

    #[test]
    #[ignore = "Requires the WPF TranslationFrameTests.CapturePopup captures"]
    fn compare_translation_frames() -> Result<()> {
        compare_captures("VNOTCH_TRANSLATION_FRAMES", true)
    }

    #[test]
    #[ignore = "Requires the WPF UpdateFrameTests, SetupFrameTests and ChangelogFrameTests captures"]
    fn compare_auxiliary_frames() -> Result<()> {
        compare_captures("VNOTCH_AUX_FRAMES", false)
    }

    #[test]
    #[ignore = "Requires the WPF TranslationFrameTests.CapturePopup content motion captures"]
    fn compare_translation_content() -> Result<()> {
        compare_captures("VNOTCH_TRANSLATION_CONTENT_FRAMES", true)
    }

    #[test]
    #[ignore = "Requires an isolated WPF setup capture"]
    fn compare_isolated_setup() -> Result<()> {
        compare_captures("VNOTCH_SETUP_FRAMES", false)
    }

    fn compare_captures(variable: &str, translation: bool) -> Result<()> {
        let output = std::env::var_os(variable).ok_or_else(|| format!("Missing {variable}"))?;
        let root = Path::new(&output);
        let mut trace = File::create(root.join("native.csv"))?;
        writeln!(
            trace,
            "language,dpi,phase,frame,similarity,exact,wpf_width,wpf_height,native_width,native_height,valid,exact_zero_rgba"
        )?;
        let locale = LocaleService::new(&[]);
        let mut failed = 0;
        let languages = if translation {
            crate::onboarding::LANGUAGES
                .iter()
                .map(|entry| entry.0)
                .collect::<Vec<_>>()
        } else {
            vec!["en", "vi"]
        };
        for language in languages {
            locale.set_language(language);
            let folder = if translation {
                root.to_owned()
            } else {
                root.join(language)
            };
            for dpi in [96, 120, 144] {
                let mut series = Series {
                    folder: &folder,
                    locale: &locale,
                    dpi,
                    trace: &mut trace,
                    failed: 0,
                    translation,
                };
                if translation {
                    series.popup(variable == "VNOTCH_TRANSLATION_CONTENT_FRAMES")?;
                } else if variable == "VNOTCH_SETUP_FRAMES" {
                    series.setup()?;
                } else {
                    series.update()?;
                    series.confirmations()?;
                    series.setup()?;
                    series.history()?;
                }
                failed += series.failed;
            }
        }
        assert_eq!(failed, 0, "Auxiliary frames below 99% or invalid");
        Ok(())
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Run and report the complete language, DPI and settings page matrix"
)]
pub fn settings(directory: &Path, all_locales: bool) -> Result<()> {
    use super::settings_editor::{Editor, Section};
    let report = if all_locales {
        "settings-locales.csv"
    } else {
        "settings.csv"
    };
    let mut output = File::create(directory.join(report))?;
    writeln!(output, "language,section,dpi,similarity,exact")?;
    let mut minimum = 100.0_f64;
    let languages = if all_locales {
        vnotch_core::i18n::LocaleService::new(&[])
            .available_languages()
            .into_iter()
            .map(|entry| entry.code)
            .collect::<Vec<String>>()
    } else {
        vec!["en".into(), "vi".into()]
    };
    if languages.is_empty() {
        return Err("No Settings locales to compare".into());
    }
    for language in languages.iter().map(String::as_str) {
        let data = settings_fixture(language, false);
        let dest = directory.join("pairs/settings").join(language);
        for dpi in [96, 120, 144] {
            let mut ui = super::settings_view::SettingsView::new(dpi)?;
            let pages =
                super::settings_editor::SECTIONS.map(|(page, _)| (page, format!("{page:?}")));
            let variants = [
                (Section::Appearance, "IdleClock".into()),
                (Section::Behavior, "IdleHide".into()),
                (Section::Behavior, "ShortcutEmpty".into()),
                (Section::Behavior, "ShortcutSet".into()),
                (Section::ControlCenter, "BatterySource".into()),
            ];
            for (page, name) in pages
                .into_iter()
                .chain(variants.into_iter().filter(|_| !all_locales))
            {
                let file = format!("{name}-{dpi}.png");
                let path = directory.join("wpf/settings").join(language).join(&file);
                let reference = crate::frame_batch::open(&path)?.into_rgba8();
                let mut editor = Editor::new(&data, page);
                if name == "IdleClock" {
                    "time".clone_into(&mut editor.data.idle_widget);
                    editor.data.idle_show_seconds = true;
                    editor.data.idle_show_date = true;
                    editor.scroll = 1728.0;
                } else if name == "IdleHide" {
                    editor.data.enable_idle_auto_hide = true;
                    editor.scroll = 1200.0;
                } else if name == "ShortcutEmpty" || name == "ShortcutSet" {
                    editor.scroll = 1572.0;
                    if name == "ShortcutSet" {
                        "Ctrl+Alt+V".clone_into(&mut editor.data.clipboard_hotkey);
                    }
                } else if name == "BatterySource" {
                    vnotch_core::settings::AUTO_BLUETOOTH_BATTERY_DEVICE_ID
                        .clone_into(&mut editor.data.battery_device_id);
                    editor.scroll = 160.0;
                }
                if page == Section::Translation {
                    editor.hardware = Some(crate::settings::translation_hardware());
                }
                if page == Section::Devices {
                    editor.devices = crate::devices::Devices::discover();
                }
                if page == Section::Performance {
                    editor.recommended = vnotch_rust::sys::m03::recommend_hardware_tier();
                }
                ui.draw(&editor)?;
                let (score, exact) = measure(&reference, &ui.image).ok_or_else(|| {
                    io::Error::other(format!("Invalid native frame: {}", path.display()))
                })?;
                save_pair(&reference, &ui.image, &dest.join(file))?;
                writeln!(output, "{language},{name},{dpi},{score:.6},{exact:.6}")?;
                minimum = minimum.min(score);
            }
        }
    }
    if minimum < 99.0 {
        return Err(io::Error::other(format!(
            "Minimum settings similarity {minimum:.4}% is below 99%"
        ))
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod liquid_glass_bench {
    use super::{Layout, MainView, Renderer, Result, Rgba, RgbaImage, SYSTEMTIME, glass_source};
    use crate::clock::Clip;
    use crate::glass::interaction::LensInput;
    use crate::glass::worker::{Pipeline, Request};
    use crate::glass::{Placement, Plan, Plate, expansion};
    use crate::motion::Frame;
    use std::fmt::Write as _;
    use std::fs;
    use std::hint::black_box;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use vnotch_core::platform::NotchView;
    use vnotch_core::power::TICKS_PER_SECOND;
    use vnotch_rust::simd::glass::swizzle_bgra_to_rgba_fast;
    use vnotch_rust::sys::m10::MediaSnapshot;

    const WARMUP: usize = 15;
    const ITERS: usize = 81;
    const DPIS: [u32; 2] = [96, 120];

    #[derive(Clone, Copy)]
    struct Stats {
        median_us: f64,
        p95_us: f64,
    }

    struct BenchRow {
        dpi: u32,
        scenario: &'static str,
        default: Option<Stats>,
        glass: Stats,
    }

    #[derive(Clone, Copy)]
    enum LensShape {
        Compact,
        Expanded512,
    }

    struct PairedRig {
        view_def: MainView,
        ui_def: Renderer,
        view_glass: MainView,
        ui_glass: Renderer,
    }

    fn bench_time(second: u16) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 15,
            wDayOfWeek: 2,
            wHour: 10,
            wMinute: 30,
            wSecond: second,
            wMilliseconds: 0,
        }
    }

    fn summarize(mut samples: Vec<Duration>) -> Stats {
        samples.sort_unstable();
        let n = samples.len();
        let p95_idx = (n * 95).div_ceil(100).saturating_sub(1).min(n - 1);
        Stats {
            median_us: samples[n / 2].as_secs_f64() * 1_000_000.0,
            p95_us: samples[p95_idx].as_secs_f64() * 1_000_000.0,
        }
    }

    fn measure_paired(
        mut run_def: impl FnMut(usize) -> Result<()>,
        mut run_glass: impl FnMut(usize) -> Result<()>,
    ) -> Result<(Stats, Stats)> {
        for i in 0..WARMUP {
            run_def(i)?;
            run_glass(i)?;
        }
        let mut def_samples = Vec::with_capacity(ITERS);
        let mut glass_samples = Vec::with_capacity(ITERS);
        for i in 0..ITERS {
            let step = WARMUP + i;
            if i % 2 == 0 {
                let t0 = Instant::now();
                run_def(step)?;
                def_samples.push(t0.elapsed());
                let t1 = Instant::now();
                run_glass(step)?;
                glass_samples.push(t1.elapsed());
            } else {
                let t1 = Instant::now();
                run_glass(step)?;
                glass_samples.push(t1.elapsed());
                let t0 = Instant::now();
                run_def(step)?;
                def_samples.push(t0.elapsed());
            }
        }
        Ok((summarize(def_samples), summarize(glass_samples)))
    }

    fn measure_single(mut run: impl FnMut(usize) -> Result<()>) -> Result<Stats> {
        for i in 0..WARMUP {
            run(i)?;
        }
        let mut samples = Vec::with_capacity(ITERS);
        for i in 0..ITERS {
            let t0 = Instant::now();
            run(WARMUP + i)?;
            samples.push(t0.elapsed());
        }
        Ok(summarize(samples))
    }

    fn swizzle_dirty(surface: &RgbaImage, dirty: Clip, dib: &mut [u8]) {
        if dirty.left >= dirty.right || dirty.top >= dirty.bottom {
            return;
        }
        let width = surface.width() as usize;
        let src = surface.as_raw();
        if dirty.left == 0 && dirty.right == surface.width() {
            let start = dirty.top as usize * width * 4;
            let end = dirty.bottom as usize * width * 4;
            swizzle_bgra_to_rgba_fast(&src[start..end], &mut dib[start..end]);
            black_box(dib.get(start));
            return;
        }
        for row in dirty.top..dirty.bottom {
            let off = row as usize * width * 4;
            let s = off + dirty.left as usize * 4;
            let e = off + dirty.right as usize * 4;
            swizzle_bgra_to_rgba_fast(&src[s..e], &mut dib[s..e]);
        }
        black_box(dib.first());
    }

    fn make_request(frame: &Frame, view: &MainView, dpi: u32, use_gpu: bool) -> Result<Request> {
        let placement = Placement {
            scale: f64::from(dpi) / 96.0,
            center: (960, 0),
            desktop: (0, 0, 1920, 1080),
            island: false,
        };
        let mut config = view.settings.liquid_glass.clone();
        config.use_gpu_refraction = use_gpu;
        let plan = Plan::new(frame, &config, placement)?;
        Ok(Request {
            plan,
            config,
            interval_ms: 1000.0 / 60.0,
            expansion: expansion(frame, view),
            input: LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        })
    }

    fn make_paired_rig(dpi: u32) -> Result<PairedRig> {
        let layout = Layout {
            island: false,
            widget: true,
        };
        let mut view_def = MainView::new(layout)?;
        "default".clone_into(&mut view_def.settings.notch_style);
        view_def.settings.enable_shadow = true;
        let mut ui_def = Renderer::new(dpi, false)?;
        ui_def.configure(&view_def.settings);
        let mut view_glass = MainView::new(layout)?;
        "liquidglass".clone_into(&mut view_glass.settings.notch_style);
        view_glass.settings.enable_shadow = true;
        let mut ui_glass = Renderer::new(dpi, false)?;
        ui_glass.configure(&view_glass.settings);
        Ok(PairedRig {
            view_def,
            ui_def,
            view_glass,
            ui_glass,
        })
    }

    fn attach_plate(
        ui: &mut Renderer,
        frame: &Frame,
        view: &MainView,
        dpi: u32,
    ) -> Result<Request> {
        let req = make_request(frame, view, dpi, true)?;
        let plate = Plate::synthetic_for_test(&req.plan, &req.config, true)?;
        ui.set_glass(Some(plate));
        ui.align_glass(&req);
        Ok(req)
    }

    fn populate_media(view: &mut MainView) {
        let song = MediaSnapshot {
            track: "Midnight City".into(),
            artist: "M83".into(),
            is_playing: true,
            duration_ticks: 243 * TICKS_PER_SECOND,
            position_ticks: 87 * TICKS_PER_SECOND,
            ..Default::default()
        };
        view.playback.update(song);
        let cover = RgbaImage::from_pixel(48, 48, Rgba([180, 90, 220, 255]));
        view.playback.artwork.receive(0, Some(cover), 0.0);
        view.navigate(NotchView::Media, 0.0);
    }

    fn populate_compact_music(view: &mut MainView) {
        let song = MediaSnapshot {
            is_playing: true,
            track: "Midnight City".into(),
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        let cover = RgbaImage::from_pixel(16, 16, Rgba([255, 75, 200, 255]));
        view.playback.artwork.receive(0, Some(cover), 0.0);
    }

    fn bench_ui_compact_settled(dpi: u32) -> Result<BenchRow> {
        let mut rig = make_paired_rig(dpi)?;
        let frame_def = rig.view_def.frame(0.0);
        let frame_glass = rig.view_glass.frame(0.0);
        let _ = attach_plate(&mut rig.ui_glass, &frame_glass, &rig.view_glass, dpi)?;
        let time = bench_time(15);
        let mut dib_def = vec![0u8; rig.ui_def.surface.as_raw().len()];
        let mut dib_glass = vec![0u8; rig.ui_glass.surface.as_raw().len()];
        let (default, glass) = measure_paired(
            |_| {
                rig.ui_def.draw(&frame_def, &time, &rig.view_def)?;
                swizzle_dirty(&rig.ui_def.surface, rig.ui_def.dirty, &mut dib_def);
                Ok(())
            },
            |_| {
                rig.ui_glass.draw(&frame_glass, &time, &rig.view_glass)?;
                swizzle_dirty(&rig.ui_glass.surface, rig.ui_glass.dirty, &mut dib_glass);
                Ok(())
            },
        )?;
        Ok(BenchRow {
            dpi,
            scenario: "ui_compact_settled",
            default: Some(default),
            glass,
        })
    }

    fn spectrum_heights(step: usize) -> [f64; 5] {
        let base = f64::from(u32::try_from(step % 7).unwrap_or(0)) * 0.11;
        [
            (0.15 + base).min(0.95),
            (0.35 + base * 0.7).min(0.95),
            (0.55 - base * 0.4).max(0.1),
            (0.25 + base * 0.8).min(0.95),
            (0.45 - base * 0.3).max(0.1),
        ]
    }

    fn bench_ui_compact_spectrum(dpi: u32) -> Result<BenchRow> {
        let mut rig = make_paired_rig(dpi)?;
        populate_compact_music(&mut rig.view_def);
        populate_compact_music(&mut rig.view_glass);
        let frame_def = rig.view_def.frame(1000.0);
        let frame_glass = rig.view_glass.frame(1000.0);
        let _ = attach_plate(&mut rig.ui_glass, &frame_glass, &rig.view_glass, dpi)?;
        let time = bench_time(15);
        let (default, glass) = measure_paired(
            |step| {
                rig.view_def.music.bars.heights = spectrum_heights(step);
                rig.ui_def.draw(&frame_def, &time, &rig.view_def)?;
                black_box(rig.ui_def.dirty);
                Ok(())
            },
            |step| {
                rig.view_glass.music.bars.heights = spectrum_heights(step);
                rig.ui_glass.draw(&frame_glass, &time, &rig.view_glass)?;
                black_box(rig.ui_glass.dirty);
                Ok(())
            },
        )?;
        Ok(BenchRow {
            dpi,
            scenario: "ui_compact_spectrum_tick",
            default: Some(default),
            glass,
        })
    }

    fn bench_ui_media_clock_tick(dpi: u32) -> Result<BenchRow> {
        let mut rig = make_paired_rig(dpi)?;
        populate_media(&mut rig.view_def);
        populate_media(&mut rig.view_glass);
        let frame_def = rig.view_def.frame(900.0);
        let frame_glass = rig.view_glass.frame(900.0);
        let _ = attach_plate(&mut rig.ui_glass, &frame_glass, &rig.view_glass, dpi)?;
        let (default, glass) = measure_paired(
            |step| {
                let time = bench_time(u16::try_from(step % 60)?);
                rig.ui_def.draw(&frame_def, &time, &rig.view_def)?;
                black_box(rig.ui_def.dirty);
                Ok(())
            },
            |step| {
                let time = bench_time(u16::try_from(step % 60)?);
                rig.ui_glass.draw(&frame_glass, &time, &rig.view_glass)?;
                black_box(rig.ui_glass.dirty);
                Ok(())
            },
        )?;
        Ok(BenchRow {
            dpi,
            scenario: "ui_media_settled_clock_tick",
            default: Some(default),
            glass,
        })
    }

    fn bench_ui_media_full_redraw(dpi: u32) -> Result<BenchRow> {
        let mut rig = make_paired_rig(dpi)?;
        populate_media(&mut rig.view_def);
        populate_media(&mut rig.view_glass);
        let (mut def_a, mut glass_a) = (rig.view_def.frame(900.0), rig.view_glass.frame(900.0));
        (def_a.glow, glass_a.glow) = (0.65, 0.65);
        let (mut def_b, mut glass_b) = (def_a, glass_a);
        (def_b.glow, glass_b.glow) = (0.66, 0.66);
        let _ = attach_plate(&mut rig.ui_glass, &glass_a, &rig.view_glass, dpi)?;
        let time = bench_time(15);
        let (default, glass) = measure_paired(
            |step| {
                let f = if step % 2 == 0 { &def_a } else { &def_b };
                rig.ui_def.draw(f, &time, &rig.view_def)?;
                black_box(rig.ui_def.dirty);
                Ok(())
            },
            |step| {
                let f = if step % 2 == 0 { &glass_a } else { &glass_b };
                rig.ui_glass.draw(f, &time, &rig.view_glass)?;
                black_box(rig.ui_glass.dirty);
                Ok(())
            },
        )?;
        Ok(BenchRow {
            dpi,
            scenario: "ui_media_full_redraw",
            default: Some(default),
            glass,
        })
    }

    fn bench_ui_morphing_frame(dpi: u32) -> Result<BenchRow> {
        let mut rig = make_paired_rig(dpi)?;
        populate_media(&mut rig.view_def);
        populate_media(&mut rig.view_glass);
        let (def_a, def_b) = (rig.view_def.frame(100.0), rig.view_def.frame(116.0));
        let (glass_a, glass_b) = (rig.view_glass.frame(100.0), rig.view_glass.frame(116.0));
        assert!(glass_a.morphing && glass_b.morphing);
        let req_a = attach_plate(&mut rig.ui_glass, &glass_a, &rig.view_glass, dpi)?;
        let req_b = make_request(&glass_b, &rig.view_glass, dpi, true)?;
        assert!(req_a.plan != req_b.plan);
        let time = bench_time(15);
        let (default, glass) = measure_paired(
            |step| {
                let f = if step % 2 == 0 { &def_a } else { &def_b };
                rig.ui_def.draw(f, &time, &rig.view_def)?;
                black_box(rig.ui_def.dirty);
                Ok(())
            },
            |step| {
                let (f, r) = if step % 2 == 0 {
                    (&glass_a, &req_a)
                } else {
                    (&glass_b, &req_b)
                };
                rig.ui_glass.align_glass(r);
                rig.ui_glass.draw(f, &time, &rig.view_glass)?;
                black_box(rig.ui_glass.dirty);
                Ok(())
            },
        )?;
        Ok(BenchRow {
            dpi,
            scenario: "ui_morphing_frame",
            default: Some(default),
            glass,
        })
    }

    fn lens_frames(view: &mut MainView, shape: LensShape, morph: bool) -> (Frame, Frame) {
        let mut frame_a = view.frame(0.0);
        if matches!(shape, LensShape::Expanded512) {
            frame_a.width = 512.0;
            frame_a.height = 128.0;
            frame_a.radius = 20.0;
        }
        let mut frame_b = frame_a;
        if morph {
            frame_a.morphing = true;
            frame_b.morphing = true;
            frame_b.width += 2.0;
        }
        (frame_a, frame_b)
    }

    fn bench_lens_cpu(
        dpi: u32,
        scenario: &'static str,
        shape: LensShape,
        morph: bool,
    ) -> Result<BenchRow> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        let (frame_a, frame_b) = lens_frames(&mut view, shape, morph);
        let req_a = make_request(&frame_a, &view, dpi, false)?;
        let req_b = make_request(&frame_b, &view, dpi, false)?;
        let src_a = glass_source(req_a.plan.source, 1);
        let src_b = if morph {
            glass_source(req_b.plan.source, 1)
        } else {
            let mut copy = src_a.clone();
            if let Some(first) = copy.first_mut() {
                *first ^= 1;
            }
            copy
        };
        let mut pipeline = Pipeline::default();
        let glass = measure_single(|step| {
            let (req, src) = if step % 2 == 0 {
                (&req_a, &src_a)
            } else {
                (&req_b, &src_b)
            };
            let plate = pipeline.process(req, src)?.ok_or("missing CPU plate")?;
            black_box(plate);
            Ok(())
        })?;
        Ok(BenchRow {
            dpi,
            scenario,
            default: None,
            glass,
        })
    }

    fn bench_lens_gpu_postprocess(dpi: u32) -> Result<BenchRow> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        let (frame_a, _) = lens_frames(&mut view, LensShape::Expanded512, false);
        let req = make_request(&frame_a, &view, dpi, true)?;
        let src_a = glass_source(req.plan.source, 1);
        let mut src_b = src_a.clone();
        if let Some(first) = src_b.first_mut() {
            *first ^= 1;
        }
        let mut pipeline = Pipeline::default();
        let glass = measure_single(|step| {
            let src = if step % 2 == 0 { &src_a } else { &src_b };
            let plate = pipeline.process(&req, src)?.ok_or("missing GPU plate")?;
            black_box(plate);
            Ok(())
        })?;
        Ok(BenchRow {
            dpi,
            scenario: "lens_gpu_postprocess_512x128",
            default: None,
            glass,
        })
    }

    fn bench_lens_gpu_align(dpi: u32) -> Result<BenchRow> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        "liquidglass".clone_into(&mut view.settings.notch_style);
        let (frame_a, frame_b) = lens_frames(&mut view, LensShape::Expanded512, true);
        let req_a = make_request(&frame_a, &view, dpi, true)?;
        let req_b = make_request(&frame_b, &view, dpi, true)?;
        let mut plate = Plate::synthetic_for_test(&req_a.plan, &req_a.config, true)?;
        let glass = measure_single(|step| {
            let req = if step % 2 == 0 { &req_a } else { &req_b };
            plate.align(req);
            black_box(plate.power);
            Ok(())
        })?;
        Ok(BenchRow {
            dpi,
            scenario: "lens_gpu_align_512x128",
            default: None,
            glass,
        })
    }

    fn format_opt(stats: Option<Stats>) -> String {
        stats.map_or_else(
            || "-".to_owned(),
            |s| format!("{:.1} / {:.1}", s.median_us, s.p95_us),
        )
    }

    fn format_report(rows: &[BenchRow]) -> String {
        let mut out = String::from(
            "# Liquid Glass vs Default Frame-Time Benchmark\n\n\
             Warmup: 15 iterations, Measured: 81 paired iterations per DPI (`us/frame`, `median / p95`).\n\n\
             | DPI | Scenario | Default med/p95 (us) | Liquid Glass med/p95 (us) | Delta (us) |\n\
             |---:|---|---:|---:|---:|\n",
        );
        for row in rows {
            let delta = row.default.map_or_else(
                || "-".to_owned(),
                |d| format!("{:+.1}", row.glass.median_us - d.median_us),
            );
            let _ = writeln!(
                out,
                "| {} | `{}` | {} | {:.1} / {:.1} | {} |",
                row.dpi,
                row.scenario,
                format_opt(row.default),
                row.glass.median_us,
                row.glass.p95_us,
                delta
            );
        }
        out.push_str("\n```json\n[\n");
        for (idx, row) in rows.iter().enumerate() {
            let sep = if idx + 1 == rows.len() { "" } else { "," };
            let def_json = row.default.map_or_else(
                || "null".to_owned(),
                |d| {
                    format!(
                        "{{\"median_us\":{:.2},\"p95_us\":{:.2}}}",
                        d.median_us, d.p95_us
                    )
                },
            );
            let _ = writeln!(
                out,
                "  {{\"dpi\":{},\"scenario\":\"{}\",\"default\":{},\"glass\":{{\"median_us\":{:.2},\"p95_us\":{:.2}}}}}{}",
                row.dpi, row.scenario, def_json, row.glass.median_us, row.glass.p95_us, sep
            );
        }
        out.push_str("]\n```\n");
        out
    }

    fn run_dpi_suite(dpi: u32, rows: &mut Vec<BenchRow>) -> Result<()> {
        rows.push(bench_ui_compact_settled(dpi)?);
        rows.push(bench_ui_compact_spectrum(dpi)?);
        rows.push(bench_ui_media_clock_tick(dpi)?);
        rows.push(bench_ui_media_full_redraw(dpi)?);
        rows.push(bench_ui_morphing_frame(dpi)?);
        rows.push(bench_lens_cpu(
            dpi,
            "lens_cpu_compact_cached",
            LensShape::Compact,
            false,
        )?);
        rows.push(bench_lens_cpu(
            dpi,
            "lens_cpu_compact_morph",
            LensShape::Compact,
            true,
        )?);
        rows.push(bench_lens_cpu(
            dpi,
            "lens_cpu_512x128_cached",
            LensShape::Expanded512,
            false,
        )?);
        rows.push(bench_lens_cpu(
            dpi,
            "lens_cpu_512x128_morph",
            LensShape::Expanded512,
            true,
        )?);
        rows.push(bench_lens_gpu_postprocess(dpi)?);
        rows.push(bench_lens_gpu_align(dpi)?);
        Ok(())
    }

    fn bench_report_path() -> PathBuf {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.ancestors().nth(3).unwrap_or(manifest);
        if root.file_name().and_then(|n| n.to_str()) == Some("glass-sandbox") {
            root.parent().unwrap_or(root).join("liquid-glass-bench.md")
        } else {
            root.join("artifacts/liquid-glass-bench.md")
        }
    }

    #[test]
    #[ignore = "perf benchmark"]
    fn bench_liquid_glass_vs_default_frame_times() -> Result<()> {
        let mut rows = Vec::new();
        for dpi in DPIS {
            run_dpi_suite(dpi, &mut rows)?;
        }
        let report = format_report(&rows);
        let path = bench_report_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, report)?;
        Ok(())
    }
}
