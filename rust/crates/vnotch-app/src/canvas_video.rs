//! Muted Canvas presentation. The reader, compressed clip and decoded samples
//! live only on the playback thread. The UI owns the last visible frame.
use crate::Result;
use crossbeam_channel::RecvTimeoutError;
use image::RgbaImage;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vnotch_rust::events::{EventQueue, LatestReceiver, LatestSender, latest_channel};
use vnotch_rust::sys::download::{DownloadConfig, DownloadRequest};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MFCreateAttributes,
    MFCreateMFByteStreamOnStream, MFCreateMediaType, MFCreateSourceReaderFromByteStream,
    MFMediaType_Video, MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, StructuredStorage::PROPVARIANT,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::GUID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_seam_heads_stay_within_budget_and_match_playback_size() {
        let mut seam = LoopSeam::default();
        let frame = RgbaImage::new(1024, 1024);
        for _ in 0..LOOP_CACHE_LIMIT {
            seam.record_head(Duration::ZERO, &frame);
        }
        assert!(
            seam.head
                .iter()
                .map(|(_, img)| img.as_raw().len())
                .sum::<usize>()
                <= LOOP_CACHE_BYTES
        );
        seam.duration = Some(Duration::from_secs(1));
        assert_eq!(
            seam.apply(Duration::from_millis(950), frame).dimensions(),
            (1024, 1024)
        );
    }

    #[test]
    fn canvas_rejects_untrusted_sources_before_spawning_a_worker() {
        assert!(Stream::start("https://example.org/cover.mp4", 0).is_err());
    }

    #[test]
    fn decoder_observes_bgra_pitch_and_checks_input_bounds() -> Result<()> {
        let pixels = [1, 2, 3, 0, 0, 0, 0, 0, 4, 5, 6, 0, 0, 0, 0, 0];
        let image = copy_frame(&pixels, 1, 2, -8)?;
        assert_eq!(image.get_pixel(0, 0).0, [6, 5, 4, 255]);
        assert_eq!(image.get_pixel(0, 1).0, [3, 2, 1, 255]);
        assert_eq!(
            copy_frame(&pixels, 1, 2, 8)?.get_pixel(0, 0).0,
            [3, 2, 1, 255]
        );
        assert!(copy_frame(&pixels[..7], 1, 2, 8).is_err());
        assert!(copy_frame(&pixels, 3, 1, 8).is_err());
        assert!(copy_frame(&pixels, 1, 2, i32::MIN).is_err());
        assert!(copy_frame(&pixels, 0, 2, 8).is_err());
        assert!(copy_frame(&pixels, 1, 0, 8).is_err());
        Ok(())
    }

    #[test]
    fn collapse_releases_cached_frame_and_fade_settles_at_520ms() {
        let mut video = Video {
            source: Some("https://canvaz.scdn.co/clip.mp4".into()),
            frame: Some(RgbaImage::new(2, 2)),
            started: 100.0,
            ..Default::default()
        };
        assert!(video.animating(300.0, false));
        assert!(!video.animating(300.0, true));
        assert!(!video.animating(620.0, false));
        video.sync(Some("https://canvaz.scdn.co/clip.mp4"), None, 0);
        assert!(video.frame.is_none());
        assert!(video.source.is_none());
        assert!(!video.animating(300.0, false));
    }

    #[test]
    fn fade_out_retains_frame_splits_blur_opacity_and_crossfades_loop_seam() {
        let mut video = Video {
            source: Some("https://canvaz.scdn.co/clip.mp4".into()),
            frame: Some(RgbaImage::from_pixel(2, 2, image::Rgba([200, 10, 10, 255]))),
            started: 0.0,
            ..Default::default()
        };
        assert!((video.canvas_opacity(520.0, false) - 1.0).abs() < 1e-6);
        assert!(video.blur_fallback_opacity(480.0, false).abs() < 1e-6);
        video.hide_at(600.0, false);
        assert!(video.visible_frame(720.0, false).is_some());
        assert!((video.canvas_opacity(720.0, false) - 0.75).abs() < 1e-6);
        assert!(video.blur_fallback_opacity(720.0, false) > 0.5);
        video.advance(960.0, false);
        assert!(video.visible_frame(960.0, false).is_none());
        assert!((video.blur_fallback_opacity(960.0, false) - 1.0).abs() < 1e-6);
        let a = RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]));
        let b = RgbaImage::from_pixel(2, 2, image::Rgba([200, 100, 50, 255]));
        assert_eq!(
            crossfade_frames(&a, &b, 0.5).get_pixel(0, 0).0,
            [100, 50, 25, 255]
        );
    }

    #[test]
    fn repeated_hidden_syncs_do_not_reset_exit_or_blur_restore_timers() {
        let url = "https://canvaz.scdn.co/clip.mp4";
        let mut video = Video {
            source: Some(url.into()),
            frame: Some(RgbaImage::new(2, 2)),
            started: 0.0,
            ..Default::default()
        };
        video.sync_at((Some(url), None), 0, (600.0, false));
        assert_eq!(video.fade_out_started, Some(600.0));
        assert_eq!(video.blur_restore_started, Some(600.0));
        video.sync_at((None, None), 0, (660.0, false));
        video.sync_at((Some(url), None), 0, (720.0, false));
        assert_eq!(video.fade_out_started, Some(600.0));
        assert_eq!(video.blur_restore_started, Some(600.0));
        assert!((video.canvas_opacity(720.0, false) - 0.75).abs() < 1e-6);
        video.sync_at((None, None), 0, (860.0, false));
        assert_eq!(video.blur_restore_started, Some(600.0));
        assert!(video.visible_frame(860.0, false).is_none());
        assert!(video.blur_fallback_opacity(860.0, false) < 1.0);
        assert!(video.animating(860.0, false));
        video.sync_at((None, None), 0, (880.0, true));
        assert!(!video.animating(880.0, true));
        assert!(video.blur_restore_started.is_none());
    }
}

const LOOP_SEAM_MS: u64 = 220;
const LOOP_CACHE_LIMIT: usize = 16;
const LOOP_CACHE_BYTES: usize = 16 * 1024 * 1024;

fn cubic_in_out(t: f64) -> f64 {
    let u = t.clamp(0.0, 1.0);
    if u < 0.5 {
        4.0 * u.powi(3)
    } else {
        1.0 - 4.0 * (1.0 - u).powi(3)
    }
}

pub(crate) fn crossfade_frames(from: &RgbaImage, to: &RgbaImage, t: f64) -> RgbaImage {
    if from.dimensions() != to.dimensions() {
        return from.clone();
    }
    let mix = 0.5 * (1.0 - (std::f64::consts::PI * t.clamp(0.0, 1.0)).cos());
    let mut blended = from.clone();
    for (dst, src) in blended
        .as_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(to.as_raw().as_chunks::<4>().0)
    {
        let a0 = f64::from(dst[0]);
        let a1 = f64::from(dst[1]);
        let a2 = f64::from(dst[2]);
        dst[0] = crate::render::byte(a0 + (f64::from(src[0]) - a0) * mix);
        dst[1] = crate::render::byte(a1 + (f64::from(src[1]) - a1) * mix);
        dst[2] = crate::render::byte(a2 + (f64::from(src[2]) - a2) * mix);
        dst[3] = 255;
    }
    blended
}

#[derive(Default)]
pub struct Video {
    stream: Option<Stream>,
    source: Option<String>,
    pub frame: Option<RgbaImage>,
    pub started: f64,
    fading_out_frame: Option<RgbaImage>,
    fade_out_started: Option<f64>,
    fade_out_from: f64,
    blur_restore_started: Option<f64>,
    blur_restore_from: f64,
}

impl Video {
    // None means hidden. Release the decoder and cached frame when collapsed so
    // background threads and RGBA buffers do not linger while hidden.
    #[cfg(test)]
    pub fn sync(&mut self, url: Option<&str>, playback: Option<bool>, hwnd: isize) {
        let Some((url, run)) = url.zip(playback) else {
            if self.stream.is_some()
                || self.frame.is_some()
                || self.source.is_some()
                || self.fading_out_frame.is_some()
            {
                *self = Self::default();
            }
            return;
        };
        if self.source.as_deref() != Some(url) {
            *self = Self::default();
            self.source = Some(url.to_owned());
            match Stream::start(url, hwnd) {
                Ok(stream) => self.stream = Some(stream),
                Err(error) => crate::media::report(format_args!("Prepare Canvas: {error}")),
            }
        }
        if let Some(stream) = &mut self.stream
            && run != stream.playing
        {
            stream.playing = run;
            if stream.control.publish(run).is_err() {
                self.stream = None;
                self.frame = None;
            }
        }
    }

    pub fn hide_at(&mut self, now: f64, reduced: bool) {
        if self.stream.is_none() && self.source.is_none() && self.frame.is_none() {
            if reduced {
                self.advance(now, true);
            }
            return;
        }
        let alpha = self.canvas_opacity(now, reduced);
        let blur = self.blur_fallback_opacity(now, reduced);
        self.stream = None;
        self.source = None;
        if !reduced && alpha > 0.001 {
            self.fading_out_frame = self.frame.take().or_else(|| self.fading_out_frame.take());
            self.fade_out_started = Some(now);
            self.fade_out_from = alpha;
            self.blur_restore_started = Some(now);
            self.blur_restore_from = blur;
        } else {
            self.frame = None;
            self.fading_out_frame = None;
            self.fade_out_started = None;
            self.blur_restore_started = None;
        }
    }

    pub fn sync_at(
        &mut self,
        (url, playback): (Option<&str>, Option<bool>),
        hwnd: isize,
        (now, reduced): (f64, bool),
    ) {
        let Some((next_url, run)) = url.zip(playback) else {
            self.hide_at(now, reduced);
            return;
        };
        if self.source.as_deref() != Some(next_url) {
            self.hide_at(now, reduced);
            self.source = Some(next_url.to_owned());
            match Stream::start(next_url, hwnd) {
                Ok(stream) => self.stream = Some(stream),
                Err(error) => crate::media::report(format_args!("Prepare Canvas: {error}")),
            }
        }
        if let Some(stream) = &mut self.stream
            && run != stream.playing
        {
            stream.playing = run;
            if stream.control.publish(run).is_err() {
                self.hide_at(now, reduced);
            }
        }
    }

    pub fn advance(&mut self, now: f64, reduced: bool) {
        if reduced || self.fade_out_started.is_some_and(|s| now - s >= 240.0) {
            self.fading_out_frame = None;
            self.fade_out_started = None;
        }
        if reduced || self.blur_restore_started.is_some_and(|s| now - s >= 350.0) {
            self.blur_restore_started = None;
        }
    }

    pub fn visible_frame(&self, now: f64, reduced: bool) -> Option<&RgbaImage> {
        if let Some(frame) = &self.frame {
            return Some(frame);
        }
        if !reduced && self.fade_out_started.is_some_and(|s| now - s < 240.0) {
            return self.fading_out_frame.as_ref();
        }
        None
    }

    pub fn canvas_opacity(&self, now: f64, reduced: bool) -> f64 {
        if self.frame.is_some() {
            if reduced {
                return 1.0;
            }
            let t = crate::motion::progress(now - self.started, 520.0);
            return 1.0 - (1.0 - t).powi(3);
        }
        if let Some(start) = self.fade_out_started
            && self.fading_out_frame.is_some()
            && !reduced
        {
            let t = crate::motion::progress(now - start, 240.0);
            return self.fade_out_from * (1.0 - t.powi(2));
        }
        0.0
    }

    pub fn blur_fallback_opacity(&self, now: f64, reduced: bool) -> f64 {
        if self.frame.is_some() {
            if reduced {
                return 0.0;
            }
            return 1.0 - cubic_in_out(crate::motion::progress(now - self.started, 480.0));
        }
        if let Some(start) = self.blur_restore_started
            && !reduced
        {
            let t = crate::motion::progress(now - start, 350.0);
            let eased = crate::motion::exponential(t, 4.0);
            return self.blur_restore_from + (1.0 - self.blur_restore_from) * eased;
        }
        1.0
    }

    pub fn animating(&self, now: f64, reduced: bool) -> bool {
        if reduced {
            return false;
        }
        let fade_in = self.frame.is_some() && now - self.started < 520.0;
        let fade_out = self.fading_out_frame.is_some()
            && self.fade_out_started.is_some_and(|s| now - s < 240.0);
        let blur_in = self.blur_restore_started.is_some_and(|s| now - s < 350.0);
        fade_in || fade_out || blur_in
    }

    pub(crate) fn frame_pending(&self) -> bool {
        self.stream
            .as_ref()
            .is_some_and(|active| active.output.is_wake_pending())
    }

    pub fn receive(&mut self, now: f64) -> bool {
        if !self.frame_pending() {
            return false;
        }
        let Some(frame) = self
            .stream
            .as_ref()
            .and_then(|stream| stream.output.drain_latest())
        else {
            return false;
        };
        if self.frame.is_none() && frame.is_some() {
            self.started = now;
            self.fading_out_frame = None;
            self.fade_out_started = None;
            self.blur_restore_started = None;
        }
        self.frame = frame;
        if self.frame.is_none() {
            self.stream = None;
        }
        true
    }
}

type Output = EventQueue<Option<RgbaImage>>;

struct Stream {
    download: Arc<DownloadRequest>,
    output: Arc<Output>,
    control: LatestSender<bool>,
    playing: bool,
}

impl Stream {
    fn start(url: &str, hwnd: isize) -> Result<Self> {
        if !vnotch_core::media::spotify::is_valid_canvas_url(url) {
            return Err("Invalid Canvas source".into());
        }
        let download = Arc::new(DownloadRequest::new(DownloadConfig {
            url: url.to_owned(),
            timeout_ms: 12_000,
            max_bytes: 16 * 1024 * 1024,
        })?);
        let output = Arc::new(EventQueue::new(2, hwnd, crate::window::CANVAS_FRAME));
        let (control, commands) = latest_channel();
        let frames = Arc::clone(&output);
        let request = Arc::clone(&download);
        std::thread::Builder::new()
            .name("media-canvas".into())
            .spawn(move || {
                if play(&request, &commands, &frames).is_err() && frames.target_hwnd() != 0 {
                    // The request URL may contain signed parameters.
                    crate::media::report(format_args!("Canvas download or video decoding failed"));
                    if let Err(error) = frames.push(None) {
                        crate::media::report(format_args!("Canvas end: {error}"));
                    }
                }
            })?;
        Ok(Self {
            download,
            output,
            control,
            playing: false,
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.output.set_target_hwnd(0);
        self.download.cancel();
    }
}

struct Foundation;

impl Foundation {
    fn start() -> Result<Self> {
        // SAFETY: This dedicated worker owns its COM apartment and balances
        // each successful initialization after all media interfaces are dropped.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(error.into());
            }
        }
        Ok(Self)
    }
}

impl Drop for Foundation {
    fn drop(&mut self) {
        // SAFETY: The reader and its samples have left scope on this same thread.
        unsafe {
            if let Err(error) = MFShutdown() {
                crate::media::report(format_args!("Canvas shutdown: {error}"));
            }
            CoUninitialize();
        }
    }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0.cast_unsigned();

fn dimensions(media: &IMFMediaType) -> Result<(u32, u32)> {
    // SAFETY: MF_MT_FRAME_SIZE is the packed UINT64 width and height attribute.
    let size = unsafe { media.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let width = u32::try_from(size >> 32)?;
    let height = u32::try_from(size & u64::from(u32::MAX))?;
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || width * height > 4_194_304 {
        return Err("Unsupported Canvas dimensions".into());
    }
    Ok((width, height))
}

fn reader(bytes: &[u8]) -> Result<IMFSourceReader> {
    // SAFETY: SHCreateMemStream copies the bounded response into a seekable
    // stream. The reader retains its own references to the stream and attributes.
    unsafe {
        let stream = SHCreateMemStream(Some(bytes)).ok_or("Canvas memory stream failed")?;
        let source = MFCreateMFByteStreamOnStream(&stream)?;
        let mut attributes = None;
        MFCreateAttributes(&raw mut attributes, 1)?;
        let attributes = attributes.ok_or("Missing video attributes")?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromByteStream(&source, &attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0.cast_unsigned(), false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        dimensions(&reader.GetNativeMediaType(VIDEO, 0)?)?;
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO, None, &rgb)?;
        Ok(reader)
    }
}

fn copy_frame(bytes: &[u8], width: u32, height: u32, stride: i32) -> Result<RgbaImage> {
    let pitch = stride.unsigned_abs() as usize;
    let line = width as usize * 4;
    if width == 0
        || height == 0
        || pitch < line
        || pitch
            .checked_mul(height as usize)
            .is_none_or(|n| n > bytes.len())
    {
        return Err("Invalid Canvas frame pitch".into());
    }
    // The portrait source is cropped around its center before compositing.
    // Keep only rows reachable by UniformToFill for the 240 by 190 DIP viewport.
    let rows = height.min(width.saturating_add(2));
    let mut image = RgbaImage::new(width, rows);
    let dst_stride = width as usize;
    let dst_px = image.as_mut().as_chunks_mut::<4>().0;
    let y_off = ((height - rows) / 2) as usize;
    for (row, target) in dst_px.chunks_exact_mut(dst_stride).enumerate() {
        let y = y_off + row;
        let src = if stride < 0 {
            height as usize - 1 - y
        } else {
            y
        };
        let raw = &bytes[src * pitch..src * pitch + line];
        for (dst, &[b, g, r, _]) in target.iter_mut().zip(raw.as_chunks::<4>().0) {
            *dst = [r, g, b, 255];
        }
    }
    Ok(image)
}

fn decode(sample: &IMFSample, media: &IMFMediaType) -> Result<RgbaImage> {
    let (width, height) = dimensions(media)?;
    // SAFETY: RGB32 is negotiated before reading. The locked buffer remains
    // live for the entire copy and is unlocked on both success and error.
    unsafe {
        if media.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_RGB32 {
            return Err("Canvas decoder format changed".into());
        }
        let stride = media
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(-i32::try_from(width * 4)?, u32::cast_signed);
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&raw mut ptr, None, Some(&raw mut len))?;
        let result = if ptr.is_null() || len == 0 || len > 32 * 1024 * 1024 {
            Err("Invalid Canvas buffer".into())
        } else {
            copy_frame(
                std::slice::from_raw_parts(ptr, len as usize),
                width,
                height,
                stride,
            )
        };
        buffer.Unlock()?;
        result
    }
}

fn read_sample(reader: &IMFSourceReader) -> Result<(u32, i64, Option<IMFSample>)> {
    let (mut flags, mut time, mut sample) = (0, 0, None);
    // SAFETY: Synchronous source reader, valid out parameters on the decoder thread.
    unsafe {
        reader.ReadSample(
            VIDEO,
            0,
            None,
            Some(&raw mut flags),
            Some(&raw mut time),
            Some(&raw mut sample),
        )?;
    }
    if flags & MF_SOURCE_READERF_ERROR.0.cast_unsigned() != 0 {
        return Err("Invalid Canvas sample".into());
    }
    Ok((flags, time, sample))
}

#[derive(Default)]
struct LoopSeam {
    head: Vec<(Duration, RgbaImage)>,
    duration: Option<Duration>,
}

impl LoopSeam {
    fn record_head(&mut self, delay: Duration, frame: &RgbaImage) {
        if self.duration.is_none()
            && delay <= Duration::from_millis(LOOP_SEAM_MS)
            && self.head.len() < LOOP_CACHE_LIMIT
        {
            let cached = if frame.as_raw().len() <= LOOP_CACHE_BYTES / LOOP_CACHE_LIMIT {
                frame.clone()
            } else {
                // The decoder crops the Canvas video to a square before caching.
                image::imageops::thumbnail(frame, 512, 512)
            };
            self.head.push((delay, cached));
        }
    }

    fn apply(&self, delay: Duration, frame: RgbaImage) -> RgbaImage {
        let Some(total) = self.duration else {
            return frame;
        };
        let seam = Duration::from_millis(LOOP_SEAM_MS);
        let Some(remaining) = total.checked_sub(delay) else {
            return frame;
        };
        if remaining >= seam || self.head.is_empty() {
            return frame;
        }
        let elapsed = seam.saturating_sub(remaining);
        let t = (elapsed.as_secs_f64() / seam.as_secs_f64()).clamp(0.0, 1.0);
        let head = self
            .head
            .iter()
            .min_by_key(|(at, _)| at.abs_diff(elapsed))
            .map(|(_, img)| img);
        match head {
            Some(target) if target.dimensions() != frame.dimensions() => {
                let scaled = image::imageops::resize(
                    target,
                    frame.width(),
                    frame.height(),
                    image::imageops::FilterType::Triangle,
                );
                crossfade_frames(&frame, &scaled, t)
            }
            Some(target) => crossfade_frames(&frame, target, t),
            None => frame,
        }
    }
}

fn show_sample(
    reader: &IMFSourceReader,
    sample: &IMFSample,
    (delay, seam): (Duration, &mut LoopSeam),
    output: &Output,
) -> Result<Duration> {
    if delay > Duration::from_secs(60) {
        return Err("Invalid Canvas timestamp".into());
    }
    if !output.is_wake_pending() && output.target_hwnd() != 0 {
        // SAFETY: Media type is read from the same stream as the sample.
        let media = unsafe { reader.GetCurrentMediaType(VIDEO)? };
        let decoded = decode(sample, &media)?;
        seam.record_head(delay, &decoded);
        output.push(Some(seam.apply(delay, decoded)))?;
    }
    // SAFETY: Duration is a scalar attribute on the live sample, in 100 ns ticks.
    let ticks = unsafe { sample.GetSampleDuration() }
        .unwrap_or(333_333)
        .clamp(1, 10_000_000);
    Ok(delay + Duration::from_nanos(u64::try_from(ticks)? * 100))
}

fn wait_for_frame(
    commands: &LatestReceiver<bool>,
    base: &mut Instant,
    playing: &mut bool,
    end: Duration,
) -> bool {
    loop {
        let wait = if *playing {
            end.saturating_sub(base.elapsed())
        } else {
            Duration::from_secs(60)
        };
        let started = Instant::now();
        match commands.recv_timeout(wait) {
            Ok(value) => {
                if !*playing {
                    *base += started.elapsed();
                }
                *playing = value;
            }
            Err(RecvTimeoutError::Timeout) if *playing => return true,
            Err(RecvTimeoutError::Timeout) => *base += started.elapsed(),
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

fn play(request: &DownloadRequest, commands: &LatestReceiver<bool>, output: &Output) -> Result<()> {
    let bytes = request.send()?;
    if output.target_hwnd() == 0 {
        return Ok(());
    }
    let _foundation = Foundation::start()?;
    let reader = reader(&bytes)?;
    drop(bytes);
    play_samples(&reader, commands, output)
}

fn reset_loop_stream(
    reader: &IMFSourceReader,
    seam: &mut LoopSeam,
    last_end: Duration,
    origin: &mut Option<i64>,
) -> Result<()> {
    if origin.is_none() {
        return Err("Empty Canvas stream".into());
    }
    if seam.duration.is_none() && !last_end.is_zero() {
        seam.duration = Some(last_end);
    }
    // SAFETY: GUID_NULL selects 100 ns units and the PROPVARIANT is VT_I8.
    unsafe {
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(0_i64))?;
    }
    *origin = None;
    Ok(())
}

fn play_samples(
    reader: &IMFSourceReader,
    commands: &LatestReceiver<bool>,
    output: &Output,
) -> Result<()> {
    let mut base = Instant::now();
    let mut origin = None;
    let mut playing = false;
    let mut empty = 0;
    let mut last_end = Duration::ZERO;
    let mut seam = LoopSeam::default();
    loop {
        let (flags, time, sample) = read_sample(reader)?;
        if let Some(sample) = sample {
            empty = 0;
            let delta = time.saturating_sub(*origin.get_or_insert(time)).max(0);
            let delay = Duration::from_nanos(u64::try_from(delta)?.saturating_mul(100));
            last_end = show_sample(reader, &sample, (delay, &mut seam), output)?;
            if !wait_for_frame(commands, &mut base, &mut playing, last_end) {
                return Ok(());
            }
        } else {
            empty += 1;
            if empty > 16 || output.target_hwnd() == 0 {
                return Ok(());
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned() != 0 {
            reset_loop_stream(reader, &mut seam, last_end, &mut origin)?;
            base = Instant::now();
        }
    }
}
