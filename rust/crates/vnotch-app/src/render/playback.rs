use super::backdrop::BackdropPainter;
use super::calendar::CalendarPass;
use super::cover::CoverPainter;
use super::labels::MediaLabels;
use super::lyrics::LyricsPass;
use super::spectrum::SpectrumLayer;
use super::tiles::TilePainter;
use super::transport::TransportPainter;
use super::viewport::CoverBounds;
use super::{Renderer, WIDTH, media_content_width};
use crate::media::TRACK_LEFT;
use crate::motion::{Frame, MainView};
use windows_sys::Win32::Foundation::SYSTEMTIME;

pub(super) fn media_layer(
    renderer: &mut Renderer,
    frame: &Frame,
    time: &SYSTEMTIME,
    view: &MainView,
) -> crate::Result<()> {
    let zoom = 1.0 + frame.media_scale_delta;
    if zoom == 1.0 {
        return draw_media_layer(renderer, frame, time, view);
    }
    let top = if renderer.island { 8.0 } else { 0.0 };
    let clip = super::viewport::Viewport::from_renderer(renderer).media_clip(frame, top);
    renderer
        .scratch
        .prepare_panel(renderer.surface.dimensions());
    let saved_clip = renderer.active_clip.replace(clip);
    std::mem::swap(&mut renderer.surface, &mut renderer.scratch.panel_scratch);
    let result = draw_media_layer(renderer, frame, time, view);
    std::mem::swap(&mut renderer.surface, &mut renderer.scratch.panel_scratch);
    renderer.active_clip = saved_clip;
    renderer.scratch.panel_scratch_dirty = Some(clip);
    result?;
    let (cx, cy) = frame.media_pivot(f64::from(WIDTH), renderer.island);
    let pivot = (cx * renderer.scale, (top + cy) * renderer.scale);
    super::layers::composite_scaled_over(
        &mut renderer.surface,
        &renderer.scratch.panel_scratch,
        ((0.0, 0.0), clip),
        (pivot, zoom),
    );
    Ok(())
}

fn draw_media_layer(
    renderer: &mut Renderer,
    frame: &Frame,
    time: &SYSTEMTIME,
    view: &MainView,
) -> crate::Result<()> {
    let mut layer = *frame;

    let top = if renderer.island { 8.0 } else { 0.0 };
    let clip = super::viewport::Viewport::from_renderer(renderer).media_clip(frame, top);
    layer.content_y += layer.media_y;
    let width = media_content_width(&layer, view);
    let mut backdrop = BackdropPainter::bind(renderer);
    backdrop.media_background(
        &layer,
        (top, clip, width),
        (&view.playback.artwork, &view.settings),
    );
    if layer.lyrics_blend > 0.001 {
        backdrop.lyrics_background(&layer, (top, clip, width), (&view.playback, &view.settings));
    }
    media(
        renderer,
        (&layer, &frame.transport),
        (top, width),
        (&view.playback, view.settings.enable_blur_effects),
    )?;
    if layer.widget && layer.widget_alpha > 0.0 {
        draw_right_column(renderer, &layer, (top, width), (time, view))?;
    }
    Ok(())
}

fn draw_right_column(
    renderer: &mut Renderer,
    frame: &Frame,
    (top, width): (f64, f64),
    inputs: (&SYSTEMTIME, &MainView),
) -> crate::Result<()> {
    let (time, view) = inputs;
    let left = (f64::from(WIDTH) - width) / 2.0 + frame.media_x;
    let base_scale = frame.widget_scale;
    let base_y =
        top + frame.content_y + if renderer.island { 3.5 } else { 0.0 } + frame.widget_y + 80.5;
    let opacity = frame.content_alpha * frame.widget_alpha;
    CalendarPass::bind(renderer).draw_media_widget(
        (frame, time, view),
        (left, base_y),
        (base_scale, opacity),
    )?;
    LyricsPass::bind(renderer).draw_right_lyrics(
        (frame, &view.playback),
        (left, base_y),
        (base_scale, opacity),
    )
}

fn media(
    renderer: &mut Renderer,
    (frame, controls): (&Frame, &crate::media::TransportPose),
    (top, content_width): (f64, f64),
    (player, blur): (&crate::media::Playback, bool),
) -> crate::Result<()> {
    let left = (f64::from(WIDTH) - content_width) / 2.0 + frame.media_x;
    let y = top + frame.content_y + if renderer.island { 3.5 } else { 0.0 };
    thumbnail(
        renderer,
        frame,
        (&player.artwork, blur),
        (left + 63.0, y + 78.5),
    );
    let text_y = y + frame.playback_y + 24.735;
    let opacity = frame.content_alpha * frame.playback_alpha;
    let start = left + TRACK_LEFT;
    let pose = &frame.transport;
    if player.active() {
        MediaLabels::bind(renderer).track((start, text_y), player, (opacity, pose))?;
    } else {
        TilePainter::bind(renderer).empty_labels(
            (start, text_y),
            (opacity, pose.seek_hover),
            frame.idle_shimmer,
        );
    }
    let fraction = pose.seek_fraction.unwrap_or_else(|| player.fraction());
    let (transport_w, progress_w, _) = frame.collapse_waves.unwrap_or((1.0, 1.0, 1.0));
    let mut transport = TransportPainter::bind(renderer);
    transport.progress_bar(
        (start, text_y + 57.0),
        (opacity * progress_w, fraction),
        pose,
    );
    transport.controls(
        (start, text_y + 93.53),
        (opacity * transport_w, player.snapshot.is_playing, blur),
        controls,
    );
    Ok(())
}

pub(super) fn thumbnail(
    renderer: &mut Renderer,
    frame: &Frame,
    (artwork, blur): (&crate::artwork::Artwork, bool),
    center: (f64, f64),
) {
    let alpha = frame.content_alpha * frame.cover_alpha;
    let bounds = CoverBounds {
        center,
        half: 51.0,
        radius: 14.0,
        axes: (1.0, 1.0),
    };
    if frame.flying_cover.is_none() {
        CoverPainter::bind(renderer).thumbnail_images(frame, (artwork, blur), (bounds, alpha));
        if renderer.style.glass_enabled(renderer.glass.as_ref()) {
            CoverPainter::bind(renderer).thumbnail_rim(center, frame.cover_scale, alpha);
        }
        if frame.pip_alpha > 0.001 {
            MediaLabels::bind(renderer).draw_pip_badge(
                bounds,
                alpha * frame.pip_alpha,
                frame.cover_scale,
            );
        }
        let pin_zoom = frame.cover_scale * frame.transport.pin_scale;
        CoverPainter::bind(renderer).media_pin(bounds, frame.pin, (alpha, pin_zoom));
    }
}

pub(super) fn compact_music(
    renderer: &mut Renderer,
    frame: &Frame,
    top: f64,
    view: &MainView,
) -> crate::Result<()> {
    let Some(pose) = frame.music else {
        return Ok(());
    };
    let bars_alpha = frame.volume.map_or(pose.alpha, |hud| hud.visualizer_alpha);
    if pose.alpha <= 0.0 && pose.cover_alpha <= 0.0 && bars_alpha <= 0.0 {
        return Ok(());
    }
    let music_top = top + frame.completion_restore.map_or(0.0, |r| r.y);
    let Some(geom) = crate::compact_music::compact_geometry(frame, renderer.island) else {
        return Ok(());
    };
    let (scale_x, scale_y) = geom.axes;
    let left = (f64::from(WIDTH) - frame.width) * 0.5;
    let y = music_top + crate::compact_music::compact_row_center_y(frame, renderer.island, scale_y);
    CoverPainter::bind(renderer).compact_layer(
        frame,
        (&view.playback.artwork, view.settings.enable_blur_effects),
        (
            CoverBounds::compact(frame, music_top, geom),
            left,
            music_top,
        ),
    );
    if !labels_over_fill(renderer, frame) {
        compact_labels(renderer, frame, (top, None), view)?;
    }
    let x = left + frame.width - (geom.inset + 16.0) * scale_x;
    SpectrumLayer::bind(renderer).compact_bars(
        frame,
        (&view.music, &view.playback.artwork),
        ((x, y), (scale_x, scale_y), bars_alpha),
    )
}

pub(super) fn labels_over_fill(renderer: &Renderer, frame: &Frame) -> bool {
    frame.page == vnotch_core::platform::NotchView::Compact
        && (renderer.style.liquid_glass
            || (renderer.style.fill != [0; 3] && renderer.glass.is_none()))
}

pub(super) fn compact_labels(
    renderer: &mut Renderer,
    frame: &Frame,
    (top, ink): (f64, Option<crate::canvas::Color>),
    view: &MainView,
) -> crate::Result<()> {
    if frame.music.is_none_or(|pose| pose.alpha <= 0.0) {
        return Ok(());
    }
    let top = top + frame.completion_restore.map_or(0.0, |r| r.y);
    let left = (f64::from(WIDTH) - frame.width) * 0.5;
    if let Some(peek) = frame.peek.filter(|peek| peek.text_alpha > 0.0)
        && let Some(geom) = crate::compact_music::compact_geometry(frame, renderer.island)
    {
        let x = left + (geom.inset + peek.text_x) * peek.axes.0;
        let color = ink.unwrap_or(crate::canvas::WHITE);
        MediaLabels::bind(renderer).copied_label(frame, (top, x), (peek, color))?;
    }
    MediaLabels::bind(renderer).compact_title(frame, (left, top), (view, ink))
}
