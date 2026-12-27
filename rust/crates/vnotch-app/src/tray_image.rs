//! Image conversion on the serial clipboard worker, outside the Win32 clipboard lock.
use image::codecs::bmp::BmpDecoder;
use image::codecs::png::{CompressionType, FilterType, PngDecoder, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageEncoder, RgbaImage};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::thread;
use vnotch_core::VnCoreError;
use vnotch_core::clipboard::preview::{MAX_DROP_PIXELS, PREVIEW_EDGE, THUMB_FRAME_HEADER_BYTES};
use vnotch_rust::events::WM_VNOTCH_WAKE;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
use zeroize::Zeroizing;

const V5_HEADER: usize = 124;
pub const MAX_FRAME: usize = 32_000_000 * 4 + 4096;
static NEXT_THUMB_REV: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_requires_a_complete_bounded_premultiplied_frame() -> crate::Result<()> {
        let mut bytes = vec![0; 16];
        bytes[0] = 1;
        bytes[4] = 1;
        assert!(Thumbnail::new(bytes.clone()).is_err());
        bytes.extend_from_slice(&[20, 30, 50, 120]);
        let thumb = Thumbnail::new(bytes.clone())?;
        assert_eq!(thumb.pixels().unwrap().get_pixel(0, 0).0, [50, 30, 20, 120]);
        bytes[0..4].copy_from_slice(&421_u32.to_le_bytes());
        bytes.resize(16 + 421 * 4, 0);
        assert!(Thumbnail::new(bytes).is_err());
        assert!(Thumbnail::new(vec![0; 16]).is_err());
        assert!(Thumbnail::new(vec![0; 15]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_truncated_or_oversized_dib_before_allocating_pixels() {
        let mut header = [0u8; 40];
        header[..4].copy_from_slice(&40_u32.to_le_bytes());
        header[4..8].copy_from_slice(&8192_i32.to_le_bytes());
        header[8..12].copy_from_slice(&8192_i32.to_le_bytes());
        header[12..14].copy_from_slice(&1_u16.to_le_bytes());
        header[14..16].copy_from_slice(&32_u16.to_le_bytes());
        assert!(from_dib(&mut header).is_err());
        header[4..8].copy_from_slice(&2_i32.to_le_bytes());
        assert!(from_dib(&mut header).is_err());
    }

    #[test]
    fn bottom_up_padded_24_bit_bitmap_preserves_row_order() -> crate::Result<()> {
        let mut bmp = Vec::new();
        let rgb = [255, 0, 0, 0, 0, 255];
        image::codecs::bmp::BmpEncoder::new(&mut bmp).encode(
            &rgb,
            1,
            2,
            image::ExtendedColorType::Rgb8,
        )?;
        let png = from_dib(&mut bmp[14..])?;
        assert_eq!(image::load_from_memory(&png)?.to_rgb8().as_raw(), &rgb);
        Ok(())
    }
}

fn image_error(error: &image::ImageError) -> VnCoreError {
    VnCoreError::Failure(format!("Clipboard image: {error}"))
}

fn decode(source: impl ImageDecoder) -> Result<DynamicImage, VnCoreError> {
    let (width, height) = source.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_DROP_PIXELS {
        return Err(VnCoreError::LimitExceeded("Clipboard image size"));
    }
    DynamicImage::from_decoder(source).map_err(|err| image_error(&err))
}

// The image crate expects three external DWORD masks for V4/V5 bitfields.
// A packed Windows DIB already embeds them at offsets 40..56. Present that
// prefix as a V3 header adjacent to the pixels, without copying the bitmap.
fn packed_header(bytes: &mut [u8]) -> &mut [u8] {
    let Some(header) = bytes.first_chunk::<56>() else {
        return bytes;
    };
    let size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if !matches!(size, 108 | V5_HEADER)
        || size > bytes.len()
        || header[16..20] != 3_u32.to_le_bytes()
    {
        return bytes;
    }
    let start = size - 56;
    bytes.copy_within(0..56, start);
    bytes[start..start + 4].copy_from_slice(&56_u32.to_le_bytes());
    &mut bytes[start..]
}

pub fn decode_details_image(png: &[u8], max_width: u32) -> Result<RgbaImage, VnCoreError> {
    let decoder = PngDecoder::new(Cursor::new(png)).map_err(|err| image_error(&err))?;
    let image = decode(decoder)?;
    let (width, height) = (image.width(), image.height());
    let limit = max_width.max(1);
    if width <= limit {
        return Ok(image.into_rgba8());
    }
    let scaled_h = (u64::from(height) * u64::from(limit) / u64::from(width)).max(1);
    let target_h = u32::try_from(scaled_h).unwrap_or(height.min(limit));
    Ok(image
        .resize(limit, target_h, image::imageops::FilterType::Triangle)
        .into_rgba8())
}

pub fn from_dib(bytes: &mut [u8]) -> Result<Vec<u8>, VnCoreError> {
    let bytes = packed_header(bytes);
    let decoder =
        BmpDecoder::new_without_file_header(Cursor::new(bytes)).map_err(|err| image_error(&err))?;
    let image = decode(decoder)?.into_rgba8();
    let (width, height) = image.dimensions();
    let pixels = Zeroizing::new(image.into_raw());
    let mut encoded = Vec::new();
    PngEncoder::new_with_quality(&mut encoded, CompressionType::Fast, FilterType::Sub)
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|err| image_error(&err))?;
    Ok(encoded)
}

/// M08 sends a fixed-size header followed by premultiplied BGRA pixels.
/// Keep a single scrubbed allocation and lend the renderer a read-only view.
pub struct Thumbnail {
    width: u32,
    height: u32,
    revision: u64,
    fitted_scale: u64,
    bytes: Zeroizing<Vec<u8>>,
}

impl Thumbnail {
    pub fn new(bytes: Vec<u8>) -> Result<Self, VnCoreError> {
        let mut bytes = Zeroizing::new(bytes);
        let invalid = VnCoreError::InvalidArg("invalid M08 thumbnail frame");
        let Some((header, pixels)) = bytes.split_at_mut_checked(THUMB_FRAME_HEADER_BYTES) else {
            return Err(invalid);
        };
        let (fields, _) = header.as_chunks::<4>();
        let width = u32::from_le_bytes(fields[0]);
        let height = u32::from_le_bytes(fields[1]);
        if !(1..=PREVIEW_EDGE).contains(&width)
            || !(1..=PREVIEW_EDGE).contains(&height)
            || pixels.len() != (width * height * 4) as usize
        {
            return Err(invalid);
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Self {
            width,
            height,
            revision: NEXT_THUMB_REV.fetch_add(1, Ordering::Relaxed),
            fitted_scale: 0,
            bytes,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_fitted(&self, scale: f64, width: u32, height: u32) -> bool {
        self.fitted_scale == scale.to_bits() && self.width == width && self.height == height
    }

    pub fn fit_for_card(mut self, target: (i32, i32), scale: f64) -> Self {
        let (Ok(target_width), Ok(target_height)) =
            (u32::try_from(target.0), u32::try_from(target.1))
        else {
            return self;
        };
        if !(1..=PREVIEW_EDGE).contains(&target_width)
            || !(1..=PREVIEW_EDGE).contains(&target_height)
            || scale <= 0.0
        {
            return self;
        }
        if self.width == target_width && self.height == target_height {
            self.fitted_scale = scale.to_bits();
            return self;
        }
        let Some(src) = self.pixels() else {
            return self;
        };
        let bytes = resample_card_cover(&src, (target_width, target_height), scale);
        Self {
            width: target_width,
            height: target_height,
            revision: NEXT_THUMB_REV.fetch_add(1, Ordering::Relaxed),
            fitted_scale: scale.to_bits(),
            bytes,
        }
    }

    pub fn pixels(&self) -> Option<image::ImageBuffer<image::Rgba<u8>, &[u8]>> {
        image::ImageBuffer::from_raw(
            self.width,
            self.height,
            &self.bytes[THUMB_FRAME_HEADER_BYTES..],
        )
    }
}

fn sample_premul_bilinear(
    src: &image::ImageBuffer<image::Rgba<u8>, &[u8]>,
    norm_x: f64,
    norm_y: f64,
) -> [u8; 4] {
    let (width, height) = (src.width(), src.height());
    if width == 0 || height == 0 {
        return [0; 4];
    }
    let pos_x = (f64::from(width) * norm_x - 0.5).clamp(0.0, f64::from(width - 1));
    let pos_y = (f64::from(height) * norm_y - 0.5).clamp(0.0, f64::from(height - 1));
    let left = crate::canvas::pixel_bound(pos_x.floor()).min(width - 1);
    let top = crate::canvas::pixel_bound(pos_y.floor()).min(height - 1);
    let right = (left + 1).min(width - 1);
    let bottom = (top + 1).min(height - 1);
    let (weight_x, weight_y) = (pos_x - f64::from(left), pos_y - f64::from(top));
    let corners = [
        src.get_pixel(left, top).0,
        src.get_pixel(right, top).0,
        src.get_pixel(left, bottom).0,
        src.get_pixel(right, bottom).0,
    ];
    std::array::from_fn(|ch| {
        let upper =
            f64::from(corners[0][ch]) * (1.0 - weight_x) + f64::from(corners[1][ch]) * weight_x;
        let lower =
            f64::from(corners[2][ch]) * (1.0 - weight_x) + f64::from(corners[3][ch]) * weight_x;
        crate::render::byte(upper * (1.0 - weight_y) + lower * weight_y)
    })
}

fn resample_card_cover(
    src: &image::ImageBuffer<image::Rgba<u8>, &[u8]>,
    (target_width, target_height): (u32, u32),
    scale: f64,
) -> Zeroizing<Vec<u8>> {
    let width = f64::from(src.width());
    let height = f64::from(src.height());
    let fit = (210.0 / width).max(158.0 / height);
    let (fitted_width, fitted_height) = (width * fit, height * fit);
    let total = THUMB_FRAME_HEADER_BYTES + (target_width as usize) * (target_height as usize) * 4;
    let mut out = Zeroizing::new(vec![0_u8; total]);
    out[0..4].copy_from_slice(&target_width.to_le_bytes());
    out[4..8].copy_from_slice(&target_height.to_le_bytes());
    let mut offset = THUMB_FRAME_HEADER_BYTES;
    for row in 0..target_height {
        let py = (f64::from(row) + 0.5) / scale;
        let norm_y = (0.5 + (py - 79.0) / fitted_height).clamp(0.0, 1.0);
        for col in 0..target_width {
            let px = (f64::from(col) + 0.5) / scale;
            let norm_x = (0.5 + (px - 105.0) / fitted_width).clamp(0.0, 1.0);
            let sample = sample_premul_bilinear(src, norm_x, norm_y);
            out[offset..offset + 4].copy_from_slice(&sample);
            offset += 4;
        }
    }
    out
}

pub struct Bitmap {
    pub png: Zeroizing<Vec<u8>>,
    pub dib: Zeroizing<Vec<u8>>,
}

impl Bitmap {
    pub fn new(png: Vec<u8>) -> Result<Self, VnCoreError> {
        let png = Zeroizing::new(png);
        let decoder =
            PngDecoder::new(Cursor::new(png.as_slice())).map_err(|err| image_error(&err))?;
        let image = decode(decoder)?.into_rgba8();
        let (width, height) = image.dimensions();
        let pixels = Zeroizing::new(image.into_raw());
        let mut dib = Zeroizing::new(vec![0_u8; V5_HEADER + pixels.len()]);
        // BITMAPV5HEADER, top-down BGRA with BI_BITFIELDS and explicit alpha.
        // The pixel limit also bounds both dimensions and the DWORD image size.
        dib[0..4].copy_from_slice(&124_u32.to_le_bytes());
        dib[4..8].copy_from_slice(&width.to_le_bytes());
        dib[8..12].copy_from_slice(&height.wrapping_neg().to_le_bytes());
        dib[12..14].copy_from_slice(&1_u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32_u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3_u32.to_le_bytes());
        dib[20..24].copy_from_slice(&(width * height * 4).to_le_bytes());
        dib[40..44].copy_from_slice(&0x00ff_0000_u32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x0000_ff00_u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x0000_00ff_u32.to_le_bytes());
        dib[52..56].copy_from_slice(&0xff00_0000_u32.to_le_bytes());
        dib[56..60].copy_from_slice(&0x7352_4742_u32.to_le_bytes());
        dib[108..112].copy_from_slice(&4_u32.to_le_bytes());
        for (pixel, out) in pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dib[V5_HEADER..].as_chunks_mut::<4>().0)
        {
            out.copy_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        Ok(Self { png, dib })
    }
}

type WeakIconSlot = Weak<OnceLock<Option<Arc<RgbaImage>>>>;
type ResolvedIcon = (WeakIconSlot, Option<Arc<RgbaImage>>);

pub enum IconRequest {
    App {
        path: String,
        slot: WeakIconSlot,
    },
    File {
        file_path: String,
        extension: String,
        slot: WeakIconSlot,
    },
}

impl IconRequest {
    fn resolve(self) -> Option<ResolvedIcon> {
        match self {
            Self::App { path, slot } => (slot.strong_count() > 0).then(|| {
                let image = crate::shell_icon_cache::extract_app_icon_arc(&path, true);
                (slot, image)
            }),
            Self::File {
                file_path,
                extension,
                slot,
            } => (slot.strong_count() > 0).then(|| {
                let image = crate::shell_icon_cache::extract_file_or_ext_icon_arc(
                    &file_path, &extension, false,
                );
                (slot, image)
            }),
        }
    }

    fn run(self) -> bool {
        let Some((slot, image)) = self.resolve() else {
            return false;
        };
        if let Some(cell) = slot.upgrade() {
            let _ = cell.set(image);
            return true;
        }
        false
    }
}

pub struct IconWorker {
    pub jobs: crossbeam_channel::Sender<IconRequest>,
    wake: Arc<AtomicBool>,
}

impl IconWorker {
    pub fn start(hwnd: isize) -> crate::Result<Self> {
        let (jobs, rx) = crossbeam_channel::bounded::<IconRequest>(32);
        let wake = Arc::new(AtomicBool::new(false));
        let wake_worker = Arc::clone(&wake);
        thread::Builder::new()
            .name("MainView.TrayIcons".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut resolved = first.run();
                    while let Ok(next) = rx.try_recv() {
                        resolved |= next.run();
                    }
                    if resolved && hwnd != 0 && !wake_worker.swap(true, Ordering::AcqRel) {
                        // SAFETY: `WM_VNOTCH_WAKE` posts integer zeros to wake the UI message pump.
                        unsafe { PostMessageW(hwnd as HWND, WM_VNOTCH_WAKE, 0, 0) };
                    }
                }
            })?;
        Ok(Self { jobs, wake })
    }

    pub fn ack_wake(&self) {
        self.wake.store(false, Ordering::Release);
    }
}
