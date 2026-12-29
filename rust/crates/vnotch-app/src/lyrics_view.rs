//! The right-hand synchronized text layer in MainWindow.xaml.
use crate::Result;
use crate::canvas::Target;
use crate::lyrics::{Cue, LINE_HEIGHT, Lyrics};
use crate::media::{MediaPalette, Playback};
use crate::text::{Font, Label, TextBox, Weight};
use vnotch_core::foundation::arena::{FrameArena, SliceSpan, StrSpan, TypedArena};
use vnotch_core::foundation::math::karaoke_progress;
use vnotch_core::i18n::{LocaleService, is_rtl_culture};
use vnotch_core::lyrics::ParsedLyricWord;
use vnotch_core::media::platform::MediaPlatform;
use vnotch_core::platform::round_to_i32_ties_even;

const WIDTH: f64 = 130.85;
const SIZE: f32 = 12.5;

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::lyrics::{LyricFormatKind, parse_lyrics};

    #[test]
    fn sung_spans_stay_lifted_while_upcoming_spans_wait() {
        assert_eq!(sung_lift(-1.0), 0.0);
        assert_eq!(sung_lift(0.0), 0.0);
        assert_eq!(sung_lift(0.5), 1.0);
        assert_eq!(sung_lift(1.0), 2.0);
        assert_eq!(sung_lift(-2.0), 2.0);
    }

    #[test]
    fn unicode_karaoke_reuses_glyphs_and_brightens_sung_words_at_each_dpi() -> Result<()> {
        let song = "[00:01.00]<00:01.00>Đêm <00:02.00>東京<00:03.00>";
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?;
        assert!(!player.lyrics.lines.words.is_empty());
        player.lyrics.current = Cue::Line(0);
        player.lyrics.reduced = true;
        let loc = LocaleService::new(&[]);
        for dpi in [96, 120, 144] {
            let mut view = View::new(dpi, &loc)?;
            let mut draw = |position| -> Result<u64> {
                player.lyrics.position = position;
                let mut image = image::RgbaImage::new(260, 220);
                let target = Target {
                    image: &mut image,
                    scale: f64::from(dpi) / 96.0,
                    opacity: 1.0,
                    origin: (150.0, 70.0),
                    clip: crate::clock::Clip {
                        left: 0,
                        top: 0,
                        right: 260,
                        bottom: 220,
                    },
                };
                view.paint(target, &player, MediaPalette::default())?;
                Ok(image.pixels().map(|p| u64::from(p[0])).sum())
            };
            let before = draw(0)?;
            let after = draw(40_000_000)?;
            assert!(before > 0 && after > before);
        }
        Ok(())
    }

    #[test]
    fn rtl_karaoke_line_highlights_right_to_left_under_ltr_ui() -> Result<()> {
        let song = "[00:01.00]<00:01.00>مرحبا <00:02.00>عالم<00:03.00>";
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?;
        (
            player.lyrics.current,
            player.lyrics.reduced,
            player.lyrics.position,
        ) = (Cue::Line(0), true, 15_000_000);
        let loc = LocaleService::new(&[]);
        let mut image = image::RgbaImage::new(260, 120);
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 260,
            bottom: 120,
        };
        let target = Target {
            image: &mut image,
            scale: 1.0,
            opacity: 1.0,
            origin: (200.0, 60.0),
            clip,
        };
        View::new(96, &loc)?.paint(target, &player, MediaPalette::default())?;
        let lit: Vec<_> = image
            .enumerate_pixels()
            .filter(|(_, _, p)| p[0] > 0)
            .map(|(x, _, p)| (x, p[0]))
            .collect();
        let mid = u32::midpoint(
            lit.iter().map(|p| p.0).min().unwrap_or(0),
            lit.iter().map(|p| p.0).max().unwrap_or(0),
        );
        let right = lit
            .iter()
            .filter(|p| p.0 > mid)
            .map(|p| p.1)
            .max()
            .unwrap_or(0);
        let left = lit
            .iter()
            .filter(|p| p.0 <= mid)
            .map(|p| p.1)
            .max()
            .unwrap_or(0);
        assert!(right > left);
        Ok(())
    }

    #[test]
    fn edge_mask_follows_the_full_line_entrance_but_never_the_settled_cue() -> Result<()> {
        let mut state = Lyrics::default();
        state.lines = parse_lyrics(b"[00:01.00]Test", false, LyricFormatKind::Lrc)?;
        state.current = Cue::Line(0);
        state.previous = Cue::Info;
        state.now = 300.0;
        assert_eq!(state.edge_fade_slide(), Some(10.0));
        state.now = 560.0;
        assert_eq!(state.edge_fade_slide(), None);
        state.now = 320.0;
        state.reduced = true;
        assert_eq!(state.edge_fade_slide(), None);
        Ok(())
    }

    #[test]
    fn edge_fade_activates_only_when_vertical_clearance_is_under_four_dips() {
        assert!(!should_apply_edge_fade(120.0, 60.0, 14.0));
        assert!(should_apply_edge_fade(100.0, 80.0, 10.0));
        assert!(edge_fade_factor(0.0).abs() < 1e-6);
        assert!((edge_fade_factor(0.04) - 0.5).abs() < 1e-6);
        assert!((edge_fade_factor(0.08) - 1.0).abs() < 1e-6);
        assert!((edge_fade_factor(0.5) - 1.0).abs() < 1e-6);
        assert!((edge_fade_factor(0.96) - 0.5).abs() < 1e-6);
        assert!(edge_fade_factor(1.0).abs() < 1e-6);
    }

    fn paint_lyrics_peak(view: &mut View, player: &Playback) -> Result<u8> {
        let mut image = image::RgbaImage::new(260, 120);
        let target = Target {
            image: &mut image,
            scale: 1.0,
            opacity: 1.0,
            origin: (200.0, 60.0),
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 260,
                bottom: 120,
            },
        };
        view.paint(target, player, MediaPalette::default())?;
        Ok(image.pixels().map(|p| p[0]).max().unwrap_or(0))
    }

    #[test]
    fn paint_applies_container_alpha_once_during_reveal_and_hide() -> Result<()> {
        use vnotch_rust::sys::m10::{MediaEvent, MediaSnapshot};

        let mut player = Playback::default();
        player.lyrics.set_active_for_test(true);
        assert!(player.lyrics.receive(MediaEvent::LyricsCompleted {
            job_id: 1,
            provider: "test".into(),
            lyrics: Some(parse_lyrics(
                b"[00:01.00]Hello",
                false,
                LyricFormatKind::Lrc
            )?),
        }));
        player.lyrics.reconcile(
            0,
            &MediaSnapshot::default(),
            crate::lyrics::Presentation {
                expanded: true,
                reduced: false,
            },
        );
        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;

        player.lyrics.sample(10_000_000, 100.0);
        assert!(player.lyrics.container_alpha(100.0).abs() < 1e-9);
        assert_eq!(paint_lyrics_peak(&mut view, &player)?, 0);

        player.lyrics.sample(10_000_000, 600.0);
        assert!((player.lyrics.container_alpha(600.0) - 1.0).abs() < 1e-9);
        let settled_peak = paint_lyrics_peak(&mut view, &player)?;
        assert!(settled_peak > 191);

        player.lyrics.hide_at(1000.0);
        player.lyrics.advance_hide(1220.0);
        let alpha = player.lyrics.container_alpha(1220.0);
        assert!(alpha > 0.5 && alpha < 0.8);
        let mid_peak = paint_lyrics_peak(&mut view, &player)?;
        assert!((f64::from(mid_peak) - f64::from(settled_peak) * alpha).abs() <= 2.0);

        player.lyrics.advance_hide(1300.0);
        assert!(player.lyrics.container_alpha(1300.0).abs() < 1e-9);
        assert_eq!(paint_lyrics_peak(&mut view, &player)?, 0);
        Ok(())
    }

    fn paint_at_scale(view: &mut View, player: &Playback, scale: f64) -> Result<image::RgbaImage> {
        let mut image = image::RgbaImage::new(260, 140);
        let target = Target {
            image: &mut image,
            scale,
            opacity: 1.0,
            origin: (200.0, 70.0),
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 260,
                bottom: 140,
            },
        };
        view.paint(target, player, MediaPalette::default())?;
        Ok(image)
    }

    fn split_peaks(image: &image::RgbaImage) -> (u8, u8) {
        let lit: Vec<_> = image
            .enumerate_pixels()
            .filter(|(_, _, p)| p[0] > 0)
            .map(|(x, _, p)| (x, p[0]))
            .collect();
        let mid = u32::midpoint(
            lit.iter().map(|p| p.0).min().unwrap_or(0),
            lit.iter().map(|p| p.0).max().unwrap_or(0),
        );
        let left = lit
            .iter()
            .filter(|p| p.0 < mid)
            .map(|p| p.1)
            .max()
            .unwrap_or(0);
        let right = lit
            .iter()
            .filter(|p| p.0 >= mid)
            .map(|p| p.1)
            .max()
            .unwrap_or(0);
        (left, right)
    }

    #[test]
    fn ltr_karaoke_under_rtl_ui_sweeps_left_to_right_and_preserves_font_cache() -> Result<()> {
        let loc = LocaleService::new(&[]);
        loc.set_language("ar");
        let mut view = View::new(96, &loc)?;
        let _ = view.bold.label("probe", 12.0)?;
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(
            b"[00:01.00]<00:01.00>Hello <00:02.00>world<00:03.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        (
            player.lyrics.current,
            player.lyrics.reduced,
            player.lyrics.position,
        ) = (Cue::Line(0), true, 15_000_000);
        let (left, right) = split_peaks(&paint_at_scale(&mut view, &player, 1.0)?);
        assert!(left > right);
        assert!(view.bold.has_cached_label("probe", 12.0));
        Ok(())
    }

    #[test]
    fn mixed_bidi_line_records_per_word_visual_bounds_and_direction() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        let song = "[00:01.00]<00:01.00>Hello <00:02.00>مرحبا <00:03.00>عالم<00:04.00>";
        player.lyrics.lines = parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?;
        (
            player.lyrics.current,
            player.lyrics.reduced,
            player.lyrics.position,
        ) = (Cue::Line(0), true, 15_000_000);
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        let spans = view.current.row_words(0);
        let find = |idx: usize| spans.iter().find(|s| s.index == idx);
        let (Some(hello), Some(first_ar), Some(second_ar)) = (find(0), find(1), find(2)) else {
            return Err("Missing expected mixed BiDi word spans".into());
        };
        assert!(!hello.rtl && first_ar.rtl && second_ar.rtl);
        assert!(hello.left < second_ar.left && second_ar.left < first_ar.left);
        Ok(())
    }

    #[test]
    fn outgoing_karaoke_line_freezes_progress_and_reuses_layout_on_seek() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        let song = concat!(
            "[00:01.00]<00:01.00>First <00:01.50>line<00:02.00>\n",
            "[00:02.00]<00:02.00>Second <00:02.50>line<00:03.00>"
        );
        player.lyrics.set_active_for_test(true);
        assert!(
            player
                .lyrics
                .receive(vnotch_rust::sys::m10::MediaEvent::LyricsCompleted {
                    job_id: 1,
                    provider: "test".into(),
                    lyrics: Some(parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?),
                })
        );
        player.lyrics.reconcile(
            0,
            &vnotch_rust::sys::m10::MediaSnapshot::default(),
            crate::lyrics::Presentation {
                expanded: true,
                reduced: false,
            },
        );
        player.lyrics.sample(17_000_000, 0.0);
        player.lyrics.sample(17_000_000, 500.0);
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        let prev_ptr = view.current.rows[0].label.alpha.as_ptr();
        let expected = view.current.row_opacity(0).to_vec();

        player.lyrics.sample(21_000_000, 600.0);
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert_eq!(view.previous.rows[0].label.alpha.as_ptr(), prev_ptr);
        assert_eq!(view.previous.frozen_position, Some(17_000_000));
        assert_eq!(view.previous.row_opacity(0), expected.as_slice());

        for (pos, now) in [(0, 650.0), (40_000_000, 680.0)] {
            (player.lyrics.position, player.lyrics.now) = (pos, now);
            let _ = paint_at_scale(&mut view, &player, 1.0)?;
            assert_eq!(view.previous.row_opacity(0), expected.as_slice());
        }
        Ok(())
    }

    #[test]
    fn reduced_motion_steps_karaoke_in_100ms_buckets() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(
            b"[00:01.00]<00:01.00>Hello <00:02.00>world<00:03.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        player.lyrics.current = Cue::Line(0);
        player.lyrics.reduced = true;

        player.lyrics.position = 15_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        let at_1500 = view.current.row_opacity(0).to_vec();

        player.lyrics.position = 15_900_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert_eq!(view.current.row_opacity(0), at_1500.as_slice());

        player.lyrics.position = 16_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert_ne!(view.current.row_opacity(0), at_1500.as_slice());
        Ok(())
    }

    #[test]
    fn karaoke_highlight_stays_aligned_under_media_scale_delta() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut normal_view = View::new(96, &loc)?;
        let mut zoomed_view = View::new(96, &loc)?;
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(
            b"[00:01.00]<00:01.00>Hello <00:02.00>world<00:03.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        (
            player.lyrics.current,
            player.lyrics.reduced,
            player.lyrics.position,
        ) = (Cue::Line(0), true, 15_000_000);
        let _ = paint_at_scale(&mut normal_view, &player, 1.0)?;
        let _ = paint_at_scale(&mut zoomed_view, &player, 1.25)?;
        assert_eq!(
            normal_view.current.row_opacity(0),
            zoomed_view.current.row_opacity(0)
        );
        Ok(())
    }

    #[test]
    fn wrapped_word_sweeps_sequentially_and_signed_ticks_and_overhang_hold() -> Result<()> {
        assert!((seconds(-5_000_000) + 0.5).abs() < 1e-9);
        assert!((seconds(15_000_000) - 1.5).abs() < 1e-9);

        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        let song = "[00:01.00]<00:01.00>Supercalifragilisticexpialidocious<00:03.00>";
        player.lyrics.lines = parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?;
        player.lyrics.current = Cue::Line(0);
        player.lyrics.reduced = true;

        player.lyrics.position = 14_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert!(view.current.rows.len() >= 2);
        let dim = 100.0 / 255.0;
        assert!(view.current.row_opacity(0)[0] > 0.9);
        assert!(
            view.current
                .row_opacity(1)
                .iter()
                .all(|&v| (v - dim).abs() < 1e-6)
        );

        player.lyrics.position = 29_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert!(
            view.current
                .row_opacity(0)
                .iter()
                .all(|&v| (v - 1.0).abs() < 1e-6)
        );
        // Edge overhang pixels on a fully sung line must never stay dim.
        player.lyrics.position = 35_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        for row_idx in 0..view.current.rows.len() {
            assert!(
                view.current
                    .row_opacity(row_idx)
                    .iter()
                    .all(|&v| (v - 1.0).abs() < 1e-6)
            );
        }
        Ok(())
    }

    #[test]
    fn long_karaoke_line_truncates_row_five_with_ellipsis_keeping_word_spans() -> Result<()> {
        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        let song = concat!(
            "[00:01.00]<00:01.00>alpha <00:01.50>bravo <00:02.00>charlie ",
            "<00:02.50>delta <00:03.00>echo <00:03.50>foxtrot <00:04.00>golf ",
            "<00:04.50>hotel <00:05.00>india <00:05.50>juliet <00:06.00>kilo ",
            "<00:06.50>lima <00:07.00>mike <00:07.50>november <00:08.00>oscar ",
            "<00:08.50>papa <00:09.00>quebec <00:09.50>romeo<00:10.00>"
        );
        player.lyrics.lines = parse_lyrics(song.as_bytes(), false, LyricFormatKind::Lrc)?;
        player.lyrics.current = Cue::Line(0);
        player.lyrics.reduced = true;
        player.lyrics.position = 120_000_000;
        let _ = paint_at_scale(&mut view, &player, 1.0)?;
        assert_eq!(view.current.rows.len(), 5);
        assert!(!view.current.row_words(4).is_empty());
        assert!(view.current.rows[4].label.advance / view.bold.scale() <= WIDTH + 1.0);
        let mut scratch = LyricsScratch::default();
        let (span, prefix_len) = truncate_with_ellipsis(
            &mut view.bold,
            "alpha bravo charlie delta echo foxtrot",
            &mut scratch,
        )?;
        let ellipsized = scratch.frame_arena.str(span);
        assert!(
            ellipsized.ends_with('…')
                && prefix_len < "alpha bravo charlie delta echo foxtrot".len()
        );
        Ok(())
    }

    #[test]
    fn lyrics_view_flat_frame_arena_has_zero_steady_state_reallocations_across_100_frames()
    -> Result<()> {
        fn assert_copy<T: Copy>() {}
        assert_copy::<Span>();
        assert_copy::<SliceSpan<Span>>();
        assert_copy::<SliceSpan<f64>>();

        let loc = LocaleService::new(&[]);
        let mut view = View::new(96, &loc)?;
        let mut player = Playback::default();
        player.lyrics.lines = parse_lyrics(
            b"[00:01.00]<00:01.00>Hello <00:02.00>world<00:03.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        player.lyrics.current = Cue::Search("lyrics.searching");
        player.lyrics.reduced = false;
        let mut image = image::RgbaImage::new(260, 140);
        let mut reallocs_after_warmup = 0_u64;
        for frame in 0..100_u32 {
            player.lyrics.now = f64::from(frame) * 16.0;
            player.lyrics.position = 10_000_000 + i64::from(frame) * 200_000;
            let target = Target {
                image: &mut image,
                scale: 1.0,
                opacity: 1.0,
                origin: (200.0, 70.0),
                clip: crate::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 260,
                    bottom: 140,
                },
            };
            view.paint(target, &player, MediaPalette::default())?;
            if frame == 1 {
                reallocs_after_warmup = view.scratch.frame_arena.reallocations();
            }
        }
        assert_eq!(view.scratch.frame_arena.frames_reset(), 100);
        assert_eq!(
            view.scratch.frame_arena.reallocations() - reallocs_after_warmup,
            0
        );
        Ok(())
    }
}

pub(crate) fn should_apply_edge_fade(layer_height: f64, max_text_height: f64, slide: f64) -> bool {
    layer_height > 0.0 && ((layer_height - max_text_height) * 0.5 - slide.abs()) < 4.0
}

pub(crate) fn edge_fade_factor(y_norm: f64) -> f64 {
    let y = y_norm.clamp(0.0, 1.0);
    if y < 0.08 {
        y / 0.08
    } else if y > 0.92 {
        (1.0 - y) / 0.08
    } else {
        1.0
    }
}

fn edge_fade_rows(height_px: u32) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let band = crate::canvas::pixel_bound((f64::from(height_px) * 0.08).ceil()).min(height_px);
    let bottom_start = height_px.saturating_sub(band).max(band);
    (0..band, bottom_start..height_px)
}

fn capture_edge_rows(target: &Target<'_>, out: &mut Vec<[u8; 4]>) {
    let right = target.clip.right.min(target.image.width());
    let bottom = target.clip.bottom.min(target.image.height());
    let width = right.saturating_sub(target.clip.left);
    let height_px = bottom.saturating_sub(target.clip.top);
    out.clear();
    if width == 0 || height_px == 0 {
        return;
    }
    let (top_rows, bot_rows) = edge_fade_rows(height_px);
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_raw().as_chunks::<4>();
    let left = target.clip.left as usize;
    let w = width as usize;
    for row in top_rows.chain(bot_rows) {
        let start = (target.clip.top + row) as usize * stride + left;
        out.extend_from_slice(&pixels[start..start + w]);
    }
}

fn apply_vertical_edge_fade(target: &mut Target<'_>, background: &[[u8; 4]]) {
    let right = target.clip.right.min(target.image.width());
    let bottom = target.clip.bottom.min(target.image.height());
    let width = right.saturating_sub(target.clip.left);
    let height_px = bottom.saturating_sub(target.clip.top);
    if width == 0 || height_px == 0 {
        return;
    }
    let (top_rows, bot_rows) = edge_fade_rows(height_px);
    let height = f64::from(height_px);
    let w = width as usize;
    for (slot, row) in top_rows.chain(bot_rows).enumerate() {
        let mask = edge_fade_factor((f64::from(row) + 0.5) / height);
        if mask >= 0.999 {
            continue;
        }
        let py = target.clip.top + row;
        let base = slot * w;
        for col in 0..width {
            let px = target.clip.left + col;
            let dst = target.image.get_pixel_mut(px, py);
            let bg = background[base + col as usize];
            for ch in 0..4 {
                let bg_ch = f64::from(bg[ch]);
                let dst_ch = f64::from(dst.0[ch]);
                dst.0[ch] = crate::render::byte(bg_ch + (dst_ch - bg_ch) * mask);
            }
        }
    }
}

const OVERHANG_TOLERANCE: f64 = 2.0;

#[derive(Clone, Copy)]
struct Span {
    index: usize,
    left: f64,
    width: f64,
    prior_width: f64,
    total_width: f64,
    rtl: bool,
}

struct Row {
    label: Label,
    words: SliceSpan<Span>,
    opacity: SliceSpan<f64>,
}

#[derive(Default)]
struct LyricsScratch {
    frame_arena: FrameArena,
    line_spans: TypedArena<StrSpan>,
    word_indices: TypedArena<usize>,
    word_ranges: TypedArena<(usize, usize)>,
    word_widths: Vec<f64>,
    ellipsis_buf: String,
    boxes: TypedArena<TextBox>,
    box_groups: TypedArena<SliceSpan<TextBox>>,
    clusters: Vec<(usize, f64)>,
}

impl LyricsScratch {
    fn reset_frame(&mut self) {
        self.frame_arena.reset();
        self.line_spans.reset();
        self.word_indices.reset();
        self.word_ranges.reset();
        self.boxes.reset();
        self.box_groups.reset();
    }
}

#[derive(Default)]
struct Line {
    text: String,
    words: Vec<ParsedLyricWord>,
    rows: Vec<Row>,
    spans: TypedArena<Span>,
    opacities: TypedArena<f64>,
    starts: Vec<f64>,
    ends: Vec<f64>,
    sung: Vec<f64>,
    painted_position: Option<i64>,
    frozen_position: Option<i64>,
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Lyric timestamps are within hours, well inside f64 53-bit exact integer range"
)]
fn seconds(ticks: i64) -> f64 {
    ticks as f64 / 10_000_000.0
}

fn truncate_with_ellipsis(
    font: &mut Font,
    row: &str,
    scratch: &mut LyricsScratch,
) -> Result<(StrSpan, usize)> {
    font.clusters_into("…", SIZE, &mut scratch.clusters)?;
    let ellipsis_w = scratch.clusters.last().map_or(0.0, |c| c.1);
    let budget = (WIDTH - ellipsis_w).max(0.0);
    font.clusters_into(row, SIZE, &mut scratch.clusters)?;
    let fit_units = scratch
        .clusters
        .iter()
        .take_while(|&&(_, w)| w <= budget)
        .last()
        .map_or(0, |&(units, _)| units);
    let mut cut = 0;
    let mut seen = 0;
    for (byte, ch) in row.char_indices() {
        if seen >= fit_units {
            break;
        }
        seen += ch.len_utf16();
        if seen <= fit_units {
            cut = byte + ch.len_utf8();
        }
    }
    let prefix = row[..cut].trim_end();
    let span = scratch
        .frame_arena
        .push_fmt(format_args!("{prefix}…"))
        .ok_or("FrameArena text overflow")?;
    Ok((span, prefix.len()))
}

fn collect_row_word_ranges(
    words: &[ParsedLyricWord],
    (start, end): (usize, usize),
    scratch: &mut LyricsScratch,
) -> Result<()> {
    scratch.word_indices.reset();
    scratch.word_ranges.reset();
    for (index, word) in words.iter().enumerate() {
        let left = word.utf8_offset as usize;
        let right = left.saturating_add(word.utf8_len as usize);
        if left >= end || right <= start {
            continue;
        }
        let _ = scratch
            .word_indices
            .push(index)
            .ok_or("word_indices overflow")?;
        let _ = scratch
            .word_ranges
            .push((left.saturating_sub(start), right.min(end) - start))
            .ok_or("word_ranges overflow")?;
    }
    Ok(())
}

fn append_row_spans(line: &mut Line, scratch: &mut LyricsScratch) -> Result<SliceSpan<Span>> {
    let span_start = line.spans.begin_slice().ok_or("span arena overflow")?;
    for (&index, &group) in scratch
        .word_indices
        .as_slice()
        .iter()
        .zip(scratch.box_groups.as_slice())
    {
        for &tb in scratch.boxes.slice(group) {
            let prior_width = scratch.word_widths[index];
            scratch.word_widths[index] += tb.width;
            let _ = line
                .spans
                .push(Span {
                    index,
                    left: tb.left,
                    width: tb.width,
                    prior_width,
                    total_width: 0.0,
                    rtl: tb.rtl,
                })
                .ok_or("span arena overflow")?;
        }
    }
    Ok(line.spans.finish_slice(span_start))
}

fn layout_row_into(
    font: &mut Font,
    (row_text, bounds): (&str, (usize, usize)),
    words: &[ParsedLyricWord],
    (line, scratch): (&mut Line, &mut LyricsScratch),
) -> Result<Row> {
    if words.is_empty() || row_text.is_empty() {
        let label = font.private_label(row_text, SIZE)?;
        let opacity = line
            .opacities
            .push_repeated(0.0, label.width)
            .ok_or("opacity arena overflow")?;
        return Ok(Row {
            label,
            words: SliceSpan::EMPTY,
            opacity,
        });
    }
    collect_row_word_ranges(words, bounds, scratch)?;
    scratch.boxes.reset();
    scratch.box_groups.reset();
    let label = font.private_label_with_flat_boxes(
        (row_text, SIZE, scratch.word_ranges.as_slice()),
        (&mut scratch.boxes, &mut scratch.box_groups),
    )?;
    let words_span = append_row_spans(line, scratch)?;
    let opacity = line
        .opacities
        .push_repeated(0.0, label.width)
        .ok_or("opacity arena overflow")?;
    Ok(Row {
        label,
        words: words_span,
        opacity,
    })
}

fn resolve_span<'a>(spans: &'a [Span], next: &mut usize, x: f64, advance: f64) -> Option<&'a Span> {
    while spans.get(*next).is_some_and(|w| x >= w.left + w.width) {
        *next += 1;
    }
    if let Some(curr) = spans.get(*next) {
        if x >= curr.left {
            return Some(curr);
        }
        if let Some(prev) = next.checked_sub(1).and_then(|i| spans.get(i)) {
            let d_prev = x - (prev.left + prev.width);
            let d_curr = curr.left - x;
            let (best, dist) = if d_prev <= d_curr {
                (prev, d_prev)
            } else {
                (curr, d_curr)
            };
            return (dist <= OVERHANG_TOLERANCE).then_some(best);
        }
        return (curr.left <= OVERHANG_TOLERANCE || curr.left - x <= OVERHANG_TOLERANCE)
            .then_some(curr);
    }
    spans.last().filter(|last| {
        let right = last.left + last.width;
        advance - right <= OVERHANG_TOLERANCE || x - right <= OVERHANG_TOLERANCE
    })
}

fn sung_lift(progress: f64) -> f64 {
    // karaoke_progress marks completed spans with -2 and future spans with -1.
    let p = if progress <= -2.0 {
        1.0
    } else {
        progress.clamp(0.0, 1.0)
    };
    2.0 * p * p * (3.0 - 2.0 * p)
}

fn span_highlight(span: &Span, sung: &[f64], x: f64) -> f64 {
    let p = sung[span.index];
    if p <= -2.0 {
        return 1.0;
    }
    let local = if span.rtl {
        (span.left + span.width - x).clamp(0.0, span.width)
    } else {
        (x - span.left).clamp(0.0, span.width)
    };
    let fraction = (span.prior_width + local) / span.total_width;
    ((1.28 * p - fraction) / 0.28).clamp(0.0, 1.0)
}

fn finalize_row_widths(line: &mut Line, word_widths: &[f64]) {
    for row in &mut line.rows {
        let row_spans = line.spans.slice_mut(row.words);
        for span in row_spans.iter_mut() {
            span.total_width = word_widths[span.index];
        }
        row_spans.sort_by(|a, b| a.left.total_cmp(&b.left));
    }
}

fn build_rows_into(
    font: &mut Font,
    (text, words): (&str, &[ParsedLyricWord]),
    line: &mut Line,
    scratch: &mut LyricsScratch,
) -> Result<()> {
    scratch.line_spans.reset();
    let wrapped = font.private_line_spans(text, (SIZE, WIDTH), &mut scratch.line_spans)?;
    let count = wrapped.len();
    let truncated = count > 5
        && scratch.line_spans.slice(wrapped)[5..]
            .iter()
            .any(|s| !s.slice(text).is_empty());
    scratch.word_widths.clear();
    scratch.word_widths.resize(words.len(), 0.0);
    let mut offset = 0;
    for idx in 0..count.min(5) {
        let row = scratch.line_spans.slice(wrapped)[idx].slice(text);
        let start = offset + text[offset..].find(row).unwrap_or(0);
        offset = start + row.len();
        let built = if truncated && idx == 4 {
            let (ellip_span, prefix_len) = truncate_with_ellipsis(font, row, scratch)?;
            let mut ellip = std::mem::take(&mut scratch.ellipsis_buf);
            ellip.clear();
            ellip.push_str(scratch.frame_arena.str(ellip_span));
            let res = layout_row_into(
                font,
                (&ellip, (start, start + prefix_len)),
                words,
                (line, scratch),
            );
            scratch.ellipsis_buf = ellip;
            res?
        } else {
            layout_row_into(font, (row, (start, offset)), words, (line, scratch))?
        };
        line.rows.push(built);
    }
    finalize_row_widths(line, &scratch.word_widths);
    Ok(())
}

impl Line {
    #[cfg(test)]
    fn row_words(&self, row: usize) -> &[Span] {
        self.rows
            .get(row)
            .map_or(&[], |r| self.spans.slice(r.words))
    }

    #[cfg(test)]
    fn row_opacity(&self, row: usize) -> &[f64] {
        self.rows
            .get(row)
            .map_or(&[], |r| self.opacities.slice(r.opacity))
    }

    fn matches(&self, text: &str, words: &[ParsedLyricWord]) -> bool {
        self.text == text && self.words == words
    }

    fn layout(
        &mut self,
        font: &mut Font,
        (text, words): (&str, &[ParsedLyricWord]),
        scratch: &mut LyricsScratch,
    ) -> Result<()> {
        self.rows.clear();
        self.spans.reset();
        self.opacities.reset();
        build_rows_into(font, (text, words), self, scratch)?;
        text.clone_into(&mut self.text);
        self.words.clear();
        self.words.extend_from_slice(words);
        self.starts.clear();
        self.starts
            .extend(words.iter().map(|w| seconds(w.start_ticks)));
        self.ends.clear();
        self.ends.extend(words.iter().map(|w| seconds(w.end_ticks)));
        self.sung.resize(words.len(), 0.0);
        self.painted_position = None;
        self.frozen_position = None;
        Ok(())
    }

    fn highlight(
        label: &Label,
        spans: &[Span],
        opacity: &mut [f64],
        (sung, font_scale): (&[f64], f64),
    ) -> Result<()> {
        let advance = label.advance / font_scale;
        // DirectWrite reports the mask origin relative to the text center.
        let left = advance * 0.5 + label.left / font_scale;
        let mut next = 0;
        for (i, value) in opacity.iter_mut().enumerate() {
            let x = (f64::from(u32::try_from(i)?) + 0.5) / font_scale + left;
            let highlight = resolve_span(spans, &mut next, x, advance)
                .map_or(0.0, |span| span_highlight(span, sung, x));
            *value = (100.0 + 155.0 * highlight) / 255.0;
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Borrow paint inputs for one pass over the karaoke mask"
    )]
    fn paint(
        &mut self,
        target: &mut Target<'_>,
        ink: [u8; 3],
        row_pose: impl Fn(f64) -> (f64, f64),
        reduced: bool,
        (position, font_scale): (i64, f64),
    ) -> Result<()> {
        let refresh = !self.words.is_empty() && self.painted_position != Some(position);
        if refresh {
            karaoke_progress(seconds(position), &self.starts, &self.ends, &mut self.sung)?;
        }
        let center = (f64::from(u32::try_from(self.rows.len())?) - 1.0) * 0.5;
        let opacity = target.opacity;
        for (index, row) in self.rows.iter().enumerate() {
            let index = f64::from(u32::try_from(index)?);
            let (alpha, offset) = row_pose(index);
            let y = offset + (index - center) * LINE_HEIGHT;
            target.opacity = opacity * alpha;
            if self.words.is_empty() {
                target.draw_label(
                    &row.label,
                    (-row.label.advance / (2.0 * target.scale), y),
                    ink,
                )?;
                continue;
            }
            if refresh {
                let spans = self.spans.slice(row.words);
                let opacities = self.opacities.slice_mut(row.opacity);
                Self::highlight(&row.label, spans, opacities, (&self.sung, font_scale))?;
            }
            let opacities = self.opacities.slice(row.opacity);
            let spans = self.spans.slice(row.words);
            let advance = row.label.advance / font_scale;
            let left = advance * 0.5 + row.label.left / font_scale;
            let mut next = 0;
            gradient(target, &row.label, (y, ink), opacities, |col| {
                if reduced {
                    return 0.0;
                }
                let x = (col + 0.5) / font_scale + left;
                resolve_span(spans, &mut next, x, advance)
                    .map_or(0.0, |span| sung_lift(self.sung[span.index]))
            })?;
        }
        target.opacity = opacity;
        self.painted_position = Some(position);
        Ok(())
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Pass displacement independently of the opacity mask"
)]
fn gradient(
    target: &mut Target<'_>,
    label: &Label,
    (y, ink): (f64, [u8; 3]),
    opacity: &[f64],
    mut column_offset: impl FnMut(f64) -> f64,
) -> Result<()> {
    if label.width == 0 {
        return Ok(());
    }
    let left =
        round_to_i32_ties_even(target.origin.0 * target.scale + label.left - label.advance * 0.5);
    let top_px = (target.origin.1 + y) * target.scale + label.top;
    for (col, &alpha) in opacity.iter().take(label.width).enumerate() {
        let Ok(x) = u32::try_from(left + i32::try_from(col)?) else {
            continue;
        };
        let shifted = top_px - column_offset(f64::from(u32::try_from(col)?)) * target.scale;
        let top = round_to_i32_ties_even(shifted.floor());
        let fraction = shifted - shifted.floor();
        let mut prior = 0.0;
        // Include a trailing transparent pixel for fractional mask coverage.
        let column = label.alpha.chunks_exact(label.width).map(|row| row[col]);
        for (row, pixel) in column.chain([0]).enumerate() {
            let current = f64::from(pixel);
            let coverage = current + fraction * (prior - current);
            prior = current;
            if coverage > 0.0
                && let Ok(y) = u32::try_from(top + i32::try_from(row)?)
            {
                target.blend((x, y), ink, alpha * coverage / 255.0);
            }
        }
    }
    Ok(())
}

pub struct View {
    bold: Font,
    semibold: Font,
    medium: Font,
    search: [String; 2],
    edge_bg: Vec<[u8; 4]>,
    scratch: LyricsScratch,
    current: Line,
    previous: Line,
    current_index: Option<usize>,
    previous_index: Option<usize>,
}

impl View {
    pub fn new(dpi: u32, loc: &LocaleService) -> Result<Self> {
        let rtl = is_rtl_culture(&loc.current_culture());
        let font = |weight| -> Result<Font> {
            let mut font = Font::animated(dpi, weight)?;
            font.set_rtl(rtl);
            Ok(font)
        };
        Ok(Self {
            bold: font(Weight::Bold)?,
            semibold: font(Weight::Semibold)?,
            medium: font(Weight::Medium)?,
            search: [loc.get("lyrics.searching"), loc.get("subtitles.searching")],
            edge_bg: Vec::new(),
            scratch: LyricsScratch::default(),
            current: Line::default(),
            previous: Line::default(),
            current_index: None,
            previous_index: None,
        })
    }

    fn sync_outgoing(&mut self, lyrics: &Lyrics) {
        if let Cue::Line(prev_i) = lyrics.previous
            && lyrics.current != Cue::Line(prev_i)
            && self.current_index == Some(prev_i)
            && let Some(prev_line) = lyrics.lines.lines.get(prev_i)
        {
            let text = lyrics.lines.line_text(prev_line);
            let words = lyrics.lines.line_words(prev_line);
            if self.current.matches(text, words) {
                let mut moved = std::mem::take(&mut self.current);
                let freeze = moved
                    .painted_position
                    .unwrap_or_else(|| lyrics.karaoke_position());
                moved.frozen_position = Some(freeze);
                self.previous = moved;
                self.previous_index = Some(prev_i);
                self.current_index = None;
            }
        }
    }

    fn ensure_line(&mut self, lyrics: &Lyrics, i: usize, outgoing: bool) -> Result<()> {
        let Some(line) = lyrics.lines.lines.get(i) else {
            return Ok(());
        };
        let text = lyrics.lines.line_text(line);
        let words = lyrics.lines.line_words(line);
        let live_pos = lyrics.karaoke_position();
        let (cache, slot_index) = if outgoing {
            (&mut self.previous, &mut self.previous_index)
        } else {
            (&mut self.current, &mut self.current_index)
        };
        if *slot_index != Some(i) || !cache.matches(text, words) {
            cache.layout(&mut self.bold, (text, words), &mut self.scratch)?;
            *slot_index = Some(i);
            if outgoing {
                cache.frozen_position = Some(live_pos);
            }
        }
        Ok(())
    }

    fn prepare_cues(&mut self, lyrics: &Lyrics) -> Result<()> {
        for outgoing in [true, false] {
            let (alpha, _) = lyrics.pose(outgoing);
            let cue = if outgoing {
                lyrics.previous
            } else {
                lyrics.current
            };
            if alpha > 0.0
                && let Cue::Line(i) = cue
            {
                self.ensure_line(lyrics, i, outgoing)?;
            }
        }
        Ok(())
    }

    fn paint_line(
        &mut self,
        target: &mut Target<'_>,
        (lyrics, ink): (&Lyrics, [u8; 3]),
        (i, distance, outgoing): (usize, f64, bool),
    ) -> Result<()> {
        if lyrics.lines.lines.get(i).is_none() {
            return Ok(());
        }
        self.ensure_line(lyrics, i, outgoing)?;
        let live_pos = lyrics.karaoke_position();
        let cache = if outgoing {
            &mut self.previous
        } else {
            &mut self.current
        };
        let pos = if outgoing {
            *cache.frozen_position.get_or_insert(live_pos)
        } else {
            live_pos
        };
        let first = if outgoing {
            -f64::from(u32::try_from(cache.rows.len())?)
        } else {
            0.0
        };
        cache.paint(
            target,
            ink,
            |index| lyrics.row_pose(outgoing, distance, first + index),
            lyrics.reduced,
            (pos, self.bold.scale()),
        )
    }

    fn cue_height(&self, cue: Cue, outgoing: bool) -> f64 {
        match cue {
            Cue::Hidden => 0.0,
            Cue::Search(_) => 16.0,
            Cue::Info => 38.0,
            Cue::Line(_) => {
                let rows = if outgoing {
                    self.previous.rows.len()
                } else {
                    self.current.rows.len()
                };
                f64::from(u32::try_from(rows.max(1)).unwrap_or(5)) * LINE_HEIGHT
            }
        }
    }

    fn needs_edge_fade(&self, target: &Target<'_>, lyrics: &Lyrics, max_slide: f64) -> bool {
        let layer_h = f64::from(target.clip.bottom.saturating_sub(target.clip.top)) / target.scale;
        let text_h = self
            .cue_height(lyrics.current, false)
            .max(self.cue_height(lyrics.previous, true));
        should_apply_edge_fade(layer_h, text_h, max_slide)
    }

    fn paint_cue(
        &mut self,
        target: &mut Target<'_>,
        (player, ink): (&Playback, [u8; 3]),
        (distance, outgoing): (f64, bool),
    ) -> Result<()> {
        let lyrics = player.lyrics.display();
        let (alpha, y) = lyrics.pose(outgoing);
        if alpha <= 0.0 {
            return Ok(());
        }
        let cue = if outgoing {
            lyrics.previous
        } else {
            lyrics.current
        };
        if !matches!(cue, Cue::Line(_)) {
            target.opacity *= alpha;
        }
        match cue {
            Cue::Hidden => Ok(()),
            Cue::Info => self.placeholder(target, player, (y, ink)),
            Cue::Search(key) => self.search(target, lyrics, (key, y, ink)),
            Cue::Line(i) => self.paint_line(target, (lyrics, ink), (i, distance, outgoing)),
        }
    }

    pub fn paint(
        &mut self,
        mut target: Target<'_>,
        player: &Playback,
        palette: MediaPalette,
    ) -> Result<()> {
        self.scratch.reset_frame();
        let lyrics = player.lyrics.display();
        let opacity = target.opacity * lyrics.container_alpha(lyrics.now);
        if opacity <= 0.001 {
            return Ok(());
        }
        self.sync_outgoing(lyrics);
        self.prepare_cues(lyrics)?;
        let distance = f64::midpoint(
            self.cue_height(lyrics.previous, true),
            self.cue_height(lyrics.current, false),
        );
        let fade = lyrics.edge_fade_slide().is_some_and(|slide| {
            let travel = if matches!(lyrics.previous, Cue::Line(_)) {
                distance
            } else {
                slide
            };
            self.needs_edge_fade(&target, lyrics, travel)
        });
        if fade {
            capture_edge_rows(&target, &mut self.edge_bg);
        }
        for outgoing in [true, false] {
            target.opacity = opacity;
            self.paint_cue(
                &mut target,
                (player, palette.title_ink),
                (distance, outgoing),
            )?;
        }
        if fade {
            apply_vertical_edge_fade(&mut target, &self.edge_bg);
        }
        Ok(())
    }

    fn search(
        &mut self,
        target: &mut Target<'_>,
        state: &Lyrics,
        (key, y, ink): (&str, f64, [u8; 3]),
    ) -> Result<()> {
        let text = &self.search[usize::from(key == "subtitles.searching")];
        let label = self.semibold.label(text, 11.5)?;
        let center = 1.5 * ((state.now - state.started) / 1600.0).fract() - 0.20;
        let width = f64::from(u32::try_from(label.width.max(1))?);
        let shimmer_span = self
            .scratch
            .frame_arena
            .push_f64_repeated(0.0, label.width)
            .ok_or("FrameArena f64 overflow")?;
        for (i, value) in self
            .scratch
            .frame_arena
            .f64s_mut(shimmer_span)
            .iter_mut()
            .enumerate()
        {
            let x = f64::from(u32::try_from(i)?) / width;
            let glow = (1.0 - (x - center).abs() / 0.25).max(0.0);
            *value = if state.reduced {
                190.0
            } else {
                105.0 + 140.0 * glow
            } / 255.0;
        }
        gradient(
            target,
            label,
            (y, ink),
            self.scratch.frame_arena.f64s(shimmer_span),
            |_| 0.0,
        )
    }

    fn artist(player: &Playback) -> &str {
        let track = player.lyrics.display_track(&player.snapshot);
        if matches!(
            MediaPlatform::parse(&track.artist),
            MediaPlatform::YouTube | MediaPlatform::YouTubeMusic | MediaPlatform::Browser
        ) {
            ""
        } else {
            track.artist.as_str()
        }
    }

    fn placeholder(
        &mut self,
        target: &mut Target<'_>,
        player: &Playback,
        (y, ink): (f64, [u8; 3]),
    ) -> Result<()> {
        let track = player.lyrics.display_track(&player.snapshot);
        let artist = Self::artist(player);
        let base = target.opacity;
        for (text, font, size, offset, strength) in [
            (track.track.as_str(), &mut self.bold, SIZE, -13.0, 1.0),
            (artist, &mut self.semibold, 10.5, 2.0, 0.75),
            (
                player.lyrics.display().provider.as_str(),
                &mut self.medium,
                9.0,
                15.0,
                0.55,
            ),
        ] {
            if text.is_empty() {
                continue;
            }
            let text = crate::canvas::Canvas {
                target: Target {
                    image: &mut *target.image,
                    ..*target
                },
                font,
            }
            .trimmed(text, WIDTH, size)?;
            let label = font.label(&text, size)?;
            target.opacity = base * strength;
            target.draw_label(
                label,
                (-label.advance / (2.0 * target.scale), y + offset),
                ink,
            )?;
        }
        Ok(())
    }
}
