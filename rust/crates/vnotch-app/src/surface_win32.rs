use super::dib_pixels::{swizzle_dirty_rows, swizzle_padded_surface, swizzle_rgba_to_bgra_scalar};
use super::{
    Frame, GetDpiForWindow, MainView, NotchView, Renderer, Result, round_to_i32_ties_even,
};
use std::cell::Cell;
use std::io;
use std::ptr::null_mut;
use vnotch_rust::sys::m12::gpu_glass::CompositionPresenter;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::UISettings;
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, ULW_ALPHA, UpdateLayeredWindow};

pub(super) struct TextScale {
    settings: UISettings,
    cookie: Option<i64>,
}

impl TextScale {
    pub(super) fn watch(hwnd: HWND) -> Option<Self> {
        let settings = UISettings::new()
            .inspect_err(|error| {
                crate::media::report(format_args!("Opening Windows text size settings: {error}"));
            })
            .ok()?;
        let handle = hwnd as isize;
        let cookie = settings
            .TextScaleFactorChanged(&TypedEventHandler::new(move |_, _| {
                // SAFETY: The callback posts a pointer-free notification to the owning UI thread.
                if unsafe { PostMessageW(handle as HWND, super::TEXT_SCALE_CHANGED, 0, 0) } == 0 {
                    crate::media::report(format_args!(
                        "Posting text size change: {}",
                        io::Error::last_os_error()
                    ));
                }
                Ok(())
            }))
            .inspect_err(|error| {
                crate::media::report(format_args!("Watching Windows text size: {error}"));
            })
            .ok();
        Some(Self { settings, cookie })
    }

    pub(super) fn dpi(
        hwnd: HWND,
        display: Option<&crate::devices::Display>,
        scale: Option<&Self>,
    ) -> Result<u32> {
        // SAFETY: The calling message loop owns this live window.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (Some(display), Some(scale)) = (display, scale) else {
            return Ok(dpi);
        };
        let factor = scale.settings.TextScaleFactor().unwrap_or_else(|error| {
            crate::media::report(format_args!("Reading Windows text size: {error}"));
            1.0
        });
        Ok(notch_dpi(dpi, factor, display.work_size()))
    }
}

impl Drop for TextScale {
    fn drop(&mut self) {
        if let Some(cookie) = self.cookie
            && let Err(error) = self.settings.RemoveTextScaleFactorChanged(cookie)
        {
            crate::media::report(format_args!("Removing text size listener: {error}"));
        }
    }
}

fn notch_dpi(dpi: u32, factor: f64, (width, height): (f64, f64)) -> u32 {
    if !factor.is_finite() || factor <= 1.0 {
        return dpi;
    }
    let fit = (width / crate::motion::MIXER_WIDTH).min(height / f64::from(crate::render::HEIGHT));
    let requested = f64::from(dpi) * factor;
    let fitted = requested.min((fit * 96.0).floor()).max(f64::from(dpi));
    round_to_i32_ties_even(fitted).unsigned_abs()
}

#[derive(Clone, Copy, PartialEq)]
struct GlassHitMask {
    center: [f32; 2],
    half: [f32; 2],
    radii: [f32; 2],
    power: f32,
}

struct WindowGlass {
    presenter: CompositionPresenter,
    mask: GlassHitMask,
    position: (i32, i32),
    opacity: u8,
}

pub(super) struct Surface<R = Renderer> {
    pub(super) renderer: R,
    composition: Option<Box<WindowGlass>>,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HBITMAP,
    pixels: *mut u8,
    pub(super) size: SIZE,
    written_bottom: Cell<u32>,
    pub(super) resized: Cell<bool>,
    pub(super) mirror_x: bool,
    pub(super) scale: f64,
}

fn top_down_dib_info(width: i32, height: i32) -> Result<BITMAPINFO> {
    Ok(BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())?,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    })
}

impl Surface<()> {
    pub(super) fn grow_menu(&mut self, mut size: SIZE, dpi: u32) -> Result<()> {
        size.cx = size.cx.max(self.size.cx);
        size.cy = size.cy.max(self.size.cy);
        let mut next = Self::allocate_surface((), size, dpi)?;
        next.composition = self.composition.take();
        *self = next;
        Ok(())
    }
}

impl<R> Surface<R> {
    pub(super) fn allocate_surface(renderer: R, size: SIZE, dpi: u32) -> Result<Self> {
        let info = top_down_dib_info(size.cx, size.cy)?;
        let mut surface = Self {
            renderer,
            composition: None,
            dc: null_mut(),
            bitmap: null_mut(),
            previous: null_mut(),
            pixels: null_mut(),
            size,
            written_bottom: Cell::new(0),
            resized: Cell::new(true),
            mirror_x: false,
            scale: f64::from(dpi) / 96.0,
        };
        surface.allocate(&info)?;
        Ok(surface)
    }

    fn allocate(&mut self, info: &BITMAPINFO) -> io::Result<()> {
        let mut data = null_mut();
        // SAFETY: This memory DC and bitmap have one owner. Drop handles partial
        // initialization and always restores the old object before deletion.
        unsafe {
            self.dc = CreateCompatibleDC(null_mut());
            if self.dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.bitmap =
                CreateDIBSection(self.dc, info, DIB_RGB_COLORS, &raw mut data, null_mut(), 0);
            if self.bitmap.is_null() || data.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.pixels = data.cast();
            self.previous = SelectObject(self.dc, self.bitmap);
            if self.previous.is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn upload(
        &mut self,
        get: impl FnOnce(&R) -> (&image::RgbaImage, crate::clock::Clip),
    ) -> Result<()> {
        let (image, clip) = get(&self.renderer);
        self.upload_pixels(image, clip)
    }

    pub(super) fn upload_pixels(
        &self,
        image: &image::RgbaImage,
        clip: crate::clock::Clip,
    ) -> Result<()> {
        if i32::try_from(image.width())? != self.size.cx
            || i32::try_from(image.height())? != self.size.cy
        {
            return Err("Layered surface size mismatch".into());
        }
        self.upload_rows(image, clip)
    }

    fn write_pixels<T>(
        &self,
        overflow: &'static str,
        write: impl FnOnce(&mut [[u8; 4]], usize) -> T,
    ) -> Result<T> {
        let stride = usize::try_from(self.size.cx)?;
        let bytes = stride
            .checked_mul(usize::try_from(self.size.cy)?)
            .and_then(|count| count.checked_mul(4))
            .ok_or(overflow)?;
        // SAFETY: allocate created a top-down 32-bpp DIB of `self.size` pixels;
        // only the UI thread writes to it before presenting.
        let dib = unsafe { std::slice::from_raw_parts_mut(self.pixels, bytes) };
        Ok(write(dib.as_chunks_mut::<4>().0, stride))
    }

    fn upload_rows(&self, image: &image::RgbaImage, clip: crate::clock::Clip) -> Result<()> {
        let dib_h = u32::try_from(self.size.cy)?;
        let clamped = crate::clock::Clip {
            top: clip.top.min(dib_h),
            bottom: clip.bottom.min(dib_h),
            ..clip
        };
        let (left, right) = if self.mirror_x {
            (image.width() - clamped.right, image.width() - clamped.left)
        } else {
            (clamped.left, clamped.right)
        };
        let (source, _) = image.as_raw().as_chunks::<4>();
        let next_written = self.write_pixels("Layered surface byte overflow", |dest, width| {
            swizzle_dirty_rows(
                (source, dest),
                (width, self.written_bottom.get(), self.mirror_x),
                (clamped, left, right),
            )
        })?;
        self.written_bottom.set(next_written);
        Ok(())
    }

    pub(super) fn upload_frame_region(&mut self, image: &image::RgbaImage) -> Result<SIZE> {
        let (width, height) = image.dimensions();
        let frame_size = SIZE {
            cx: i32::try_from(width)?,
            cy: i32::try_from(height)?,
        };
        if frame_size.cx > self.size.cx || frame_size.cy > self.size.cy {
            return Err("Layered surface capacity too small".into());
        }
        let (source, _) = image.as_raw().as_chunks::<4>();
        self.write_pixels("Layered surface overflow", |dest, dib_stride| {
            let row_w = width as usize;
            for row in 0..height as usize {
                let src_row = &source[row * row_w..(row + 1) * row_w];
                let dst_row = &mut dest[row * dib_stride..row * dib_stride + row_w];
                swizzle_rgba_to_bgra_scalar(src_row, dst_row);
            }
        })?;
        Ok(frame_size)
    }

    pub(super) fn upload_subrect(&self, image: &image::RgbaImage) -> Result<()> {
        let img_w = i32::try_from(image.width())?;
        let img_h = i32::try_from(image.height())?;
        if img_w > self.size.cx || img_h > self.size.cy {
            return Err("Layered surface size mismatch".into());
        }
        if img_w == self.size.cx && img_h == self.size.cy {
            let clip = crate::clock::Clip {
                left: 0,
                top: 0,
                right: image.width(),
                bottom: image.height(),
            };
            return self.upload_pixels(image, clip);
        }
        self.write_pixels("Layered surface byte overflow", |dest, stride| {
            swizzle_padded_surface(image, dest, stride);
        })?;
        self.written_bottom.set(u32::try_from(self.size.cy)?);
        Ok(())
    }

    fn write_glass_mask(&self, mask: GlassHitMask) -> Result<()> {
        let [cx, cy] = mask.center.map(f64::from);
        let [bx, by] = mask.half.map(f64::from);
        let power = f64::from(mask.power).max(1.);
        self.write_pixels("Glass hit mask size overflow", |pixels, stride| {
            pixels.fill([0; 4]);
            for (y, row) in (0_u32..).zip(pixels.chunks_exact_mut(stride)) {
                let py = f64::from(y) + 0.5 - cy;
                if py.abs() >= by {
                    continue;
                }
                let radius = f64::from(mask.radii[usize::from(py >= 0.)]);
                let dy = (py.abs() - by + radius).max(0.);
                let inset = if dy > 0. && radius > 0. {
                    radius * (1. - (1. - (dy / radius).powf(power)).max(0.).powf(1. / power))
                } else {
                    0.
                };
                let left = crate::canvas::pixel_bound((cx - bx + inset).round()) as usize;
                let right = crate::canvas::pixel_bound((cx + bx - inset).round()) as usize;
                row[left.min(stride)..right.min(stride)].fill([0, 0, 0, 1]);
            }
        })
    }

    pub(super) fn reset_composition(&mut self) {
        if let Some(mut state) = self.composition.take() {
            if let Err(error) = state.presenter.detach() {
                crate::media::report(format_args!("Detach glass surface: {error}"));
            }
            self.resized.set(true);
            self.written_bottom.set(self.size.cy.cast_unsigned());
        }
    }

    pub(super) fn present_glass<'a>(
        &'a mut self,
        (hwnd, position, opacity): (HWND, POINT, u8),
        glass: &crate::glass::ComposedGlass,
        controls: impl FnOnce(&'a R) -> Option<(&'a image::RgbaImage, u32)>,
    ) -> Result<()> {
        let layout = &glass.layout;
        let mask = GlassHitMask {
            center: layout.center,
            half: layout.half_size,
            radii: layout.radii,
            power: layout.power,
        };
        let point = (position.x, position.y);
        let size = (self.size.cx.cast_unsigned(), glass.rows.min(self.size.cy.cast_unsigned()));
        if self.composition.as_ref().is_some_and(|c| !c.presenter.accepts(&glass.frame)) {
            self.reset_composition();
        }
        let fresh = self.composition.is_none() || self.resized.get();
        if self.composition.is_none() {
            self.composition = Some(Box::new(WindowGlass {
                presenter: CompositionPresenter::new(hwnd as isize, &glass.frame)?,
                mask,
                position: point,
                opacity,
            }));
        }
        let state = self.composition.as_mut().ok_or("missing glass presenter")?;
        let image = controls(&self.renderer);
        if image.is_some_and(|(image, _)| image.width() != size.0 || image.height() < size.1) {
            return Err("Glass overlay size mismatch".into());
        }
        let overlay = image.map(|(image, rows)| {
            (image.as_raw().as_slice(), if fresh { size.1 } else { rows })
        });
        state.presenter.present((&glass.frame, layout), size, overlay)?;
        let write_mask = fresh || state.mask != mask;
        let update = write_mask || state.position != point || state.opacity != opacity;
        state.mask = mask;
        state.position = point;
        state.opacity = opacity;
        if write_mask {
            self.write_glass_mask(mask)?;
        }
        if update {
            self.show_at(hwnd, position, opacity)?;
        }
        Ok(())
    }

    pub(super) fn has_composition(&self) -> bool {
        self.composition.is_some()
    }

    pub(super) fn show_at(&self, hwnd: HWND, position: POINT, opacity: u8) -> Result<()> {
        self.show_frame_at(hwnd, (position, self.size), opacity)
    }

    pub(super) fn show_frame_at(
        &self,
        hwnd: HWND,
        (position, size): (POINT, SIZE),
        opacity: u8,
    ) -> Result<()> {
        let blend = BLENDFUNCTION {
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA.to_le_bytes()[0],
            ..Default::default()
        };
        let origin = POINT::default();
        // SAFETY: The selected DIB covers the requested size and the DC and blend parameters live through the upload.
        if unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &raw const position,
                &raw const size,
                self.dc,
                &raw const origin,
                0,
                &raw const blend,
                ULW_ALPHA,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        self.resized.set(false);
        Ok(())
    }

    fn ensure_dib_height(&mut self, target_cy: i32) -> Result<()> {
        if self.size.cy == target_cy {
            return Ok(());
        }
        let info = top_down_dib_info(self.size.cx, target_cy)?;
        let mut data = null_mut();
        // SAFETY: `self.dc` belongs to this UI thread. We allocate and select the new
        // top-down DIB before deleting the old bitmap so failures leave the old DIB intact.
        unsafe {
            let bitmap = CreateDIBSection(
                self.dc,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut data,
                null_mut(),
                0,
            );
            if bitmap.is_null() || data.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            if SelectObject(self.dc, bitmap).is_null() {
                DeleteObject(bitmap);
                return Err(io::Error::last_os_error().into());
            }
            DeleteObject(self.bitmap);
            self.bitmap = bitmap;
            self.pixels = data.cast();
        }
        self.size.cy = target_cy;
        self.written_bottom.set(0);
        self.resized.set(true);
        Ok(())
    }
}

impl<R> Drop for Surface<R> {
    fn drop(&mut self) {
        // SAFETY: Every non-null handle comes from allocate on this thread.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

fn compact_dib_height(scale: f64, full_cy: i32) -> i32 {
    round_to_i32_ties_even((128.0 * scale).ceil()).clamp(1, full_cy)
}

fn frame_dib_bottom(frame: &Frame, island: bool, scale: f64, full_cy: i32) -> i32 {
    let top = if island { 8.0 } else { 0.0 };
    let dip_bottom = top + frame.height + 48.0;
    round_to_i32_ties_even((dip_bottom * scale).ceil()).clamp(1, full_cy)
}

impl Surface {
    pub(super) fn new(dpi: u32, island: bool) -> Result<Self> {
        let renderer = Renderer::new(dpi, island)?;
        let scale = f64::from(dpi) / 96.0;
        let full_cy = i32::try_from(renderer.surface.height())?;
        let size = SIZE {
            cx: i32::try_from(renderer.surface.width())?,
            cy: compact_dib_height(scale, full_cy),
        };
        Self::allocate_surface(renderer, size, dpi)
    }
    fn sync_dib_tier(&mut self, (frame, view): (&Frame, &MainView), startup: bool) -> Result<()> {
        let full_h = self.renderer.surface.height();
        let full_cy = i32::try_from(full_h)?;
        let compact_cy = compact_dib_height(self.scale, full_cy);
        let needed_cy = frame_dib_bottom(frame, view.island, self.scale, full_cy);
        let needs_full = frame.page != NotchView::Compact || needed_cy > compact_cy;
        if needs_full {
            self.ensure_dib_height(full_cy)
        } else if !startup
            && view.target() == NotchView::Compact
            && !view.running()
            && frame.notification.is_none()
        {
            self.ensure_dib_height(compact_cy)
        } else {
            Ok(())
        }
    }

    pub(super) fn upload_main(
        &mut self,
        (frame, view): (&Frame, &MainView),
        clip: crate::clock::Clip,
        startup: bool,
    ) -> Result<()> {
        self.sync_dib_tier((frame, view), startup)?;
        if self.renderer.has_composed_glass() {
            return Ok(());
        }
        self.reset_composition();
        let image = &self.renderer.surface;
        if i32::try_from(image.width())? != self.size.cx
            || i32::try_from(image.height())? < self.size.cy
        {
            return Err("Layered surface size mismatch".into());
        }
        let dib_h = u32::try_from(self.size.cy)?;
        let effective_clip = if self.resized.get() {
            crate::clock::Clip {
                left: 0,
                top: 0,
                right: image.width(),
                bottom: dib_h,
            }
        } else {
            clip
        };
        self.upload_rows(image, effective_clip)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DestroyWindow, Layout, power_win32};
    use super::*;
    use windows_sys::core::w;

    #[test]
    fn submenu_buffer_keeps_both_axes_when_switching_pages() -> Result<()> {
        let mut surface = Surface::allocate_surface((), SIZE { cx: 120, cy: 80 }, 96)?;
        surface.grow_menu(SIZE { cx: 80, cy: 140 }, 96)?;
        assert_eq!((surface.size.cx, surface.size.cy), (120, 140));
        Ok(())
    }

    #[test]
    fn glass_hit_mask_tracks_resize_and_rounded_top_without_blocking_exterior() -> Result<()> {
        let surface = Surface::allocate_surface((), SIZE { cx: 112, cy: 88 }, 192)?;
        let mut mask = GlassHitMask {
            center: [56., 40.], half: [48., 32.], radii: [24., 24.], power: 3.,
        };
        surface.write_glass_mask(mask)?;
        let sample = |x: usize, y: usize| surface.write_pixels("test mask", |pixels, stride| {
            pixels[y * stride + x][3]
        });
        assert_eq!(sample(8, 8)?, 0);
        assert_eq!(sample(56, 8)?, 1);
        assert_eq!(sample(98, 40)?, 1);
        assert_eq!(sample(56, 78)?, 0);
        mask.half[0] = 32.;
        mask.radii[0] = 0.;
        surface.write_glass_mask(mask)?;
        assert_eq!(sample(24, 8)?, 1);
        assert_eq!(sample(98, 40)?, 0);
        Ok(())
    }

    #[test]
    fn text_scale_compounds_with_monitor_dpi_and_fits_the_work_area() {
        let desktop = (1920.0, 1080.0);
        assert_eq!(notch_dpi(96, 1.0, desktop), 96);
        assert_eq!(notch_dpi(144, 1.5, desktop), 216);
        assert_eq!(notch_dpi(96, 2.0, desktop), 192);
        assert_eq!(notch_dpi(144, 2.0, (1080.0, 1920.0)), 144);
        assert_eq!(notch_dpi(96, 2.0, (1280.0, 624.0)), 144);
        assert_eq!(notch_dpi(144, 1.0, (800.0, 480.0)), 144);
        assert_eq!(notch_dpi(120, f64::NAN, desktop), 120);
    }

    #[test]
    fn enlarged_notch_uses_one_scale_for_text_and_pointer_coordinates() -> Result<()> {
        let dpi = notch_dpi(96, 1.5, (1920.0, 1080.0));
        let surface = Surface::new(dpi, true)?;
        let font = crate::text::Font::new(surface.renderer.dpi)?;
        assert_eq!(font.scale(), 1.5);
        assert_eq!(surface.scale, font.scale());
        let center_x = isize::try_from(surface.size.cx / 2)?;
        let point = (36_isize << 16) | center_x;
        assert_eq!(surface.notch_point(point, 480.0, true), (240.0, 16.0));
        Ok(())
    }

    #[test]
    fn frame_region_preserves_padding_until_padded_upload_clears_it() -> Result<()> {
        let mut surface = Surface::allocate_surface((), SIZE { cx: 3, cy: 3 }, 96)?;
        let background = image::RgbaImage::from_pixel(3, 3, image::Rgba([1, 2, 3, 255]));
        surface.upload_subrect(&background)?;
        let frame = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let size = surface.upload_frame_region(&frame)?;
        assert_eq!((size.cx, size.cy), (2, 2));
        let pixel = [30, 20, 10, 255];
        let old = [3, 2, 1, 255];
        let snapshot =
            |surface: &Surface<()>| surface.write_pixels("overflow", |pixels, _| pixels.to_vec());
        assert_eq!(
            snapshot(&surface)?,
            [pixel, pixel, old, pixel, pixel, old, old, old, old]
        );
        surface.upload_subrect(&frame)?;
        let zero = [0; 4];
        assert_eq!(
            snapshot(&surface)?,
            [pixel, pixel, zero, pixel, pixel, zero, zero, zero, zero]
        );
        Ok(())
    }

    #[test]
    fn mirrored_partial_upload_writes_only_the_mirrored_pixels() -> Result<()> {
        let mut surface = Surface::allocate_surface((), SIZE { cx: 6, cy: 2 }, 96)?;
        surface.mirror_x = true;
        let image =
            image::RgbaImage::from_fn(6, 2, |x, _| image::Rgba([x.to_le_bytes()[0], 20, 30, 255]));
        surface.upload_pixels(
            &image,
            crate::clock::Clip {
                left: 1,
                right: 3,
                top: 0,
                bottom: 1,
            },
        )?;
        // SAFETY: This test owns a live top-down DIB with six BGRA pixels per row.
        let row = unsafe { std::slice::from_raw_parts(surface.pixels, 24) };
        assert_eq!(&row[..12], &[0; 12]);
        assert_eq!(&row[12..20], &[30, 20, 2, 255, 30, 20, 1, 255]);
        assert_eq!(&row[20..], &[0; 4]);
        Ok(())
    }

    #[test]
    fn surface_dirty_row_hygiene_skips_zero_tail_and_resizes_tiers_cleanly() -> Result<()> {
        let surface = Surface::allocate_surface((), SIZE { cx: 16, cy: 12 }, 96)?;
        assert_eq!(surface.written_bottom.get(), 0);
        assert!(surface.resized.get());
        let mut image = image::RgbaImage::new(16, 12);
        for x in 0..8 {
            image.put_pixel(x, 2, image::Rgba([10, 20, 30, 255]));
        }
        let full = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 16,
            bottom: 12,
        };
        surface.upload_pixels(&image, full)?;
        assert_eq!(surface.written_bottom.get(), 3);
        // SAFETY: The surface owns a 16-pixel-wide, top-down 32-bpp bitmap.
        let pixel = || unsafe { surface.pixels.add(2 * 16 * 4).cast::<[u8; 4]>().read() };
        assert_eq!(pixel(), [30, 20, 10, 255]);
        for x in 0..8 {
            image.put_pixel(x, 2, image::Rgba([0, 0, 0, 0]));
        }
        surface.upload_pixels(&image, full)?;
        assert_eq!(pixel(), [0; 4]);
        for dpi in [96_u32, 120, 144] {
            let scale = f64::from(dpi) / 96.0;
            let full_cy = round_to_i32_ties_even(f64::from(crate::render::HEIGHT) * scale);
            let compact_cy = compact_dib_height(scale, full_cy);
            assert!(compact_cy > 0 && compact_cy < full_cy);
            let compact_frame = Frame {
                height: 36.0,
                ..Default::default()
            };
            assert!(frame_dib_bottom(&compact_frame, true, scale, full_cy) <= compact_cy);
            let expanded_frame = Frame {
                height: 220.0,
                ..Default::default()
            };
            assert!(frame_dib_bottom(&expanded_frame, false, scale, full_cy) > compact_cy);
        }
        let hwnd = power_win32::create(
            null_mut(),
            POINT::default(),
            w!("VNotchDibTierTest"),
            w!(""),
        )?;
        let res = (|| -> Result<()> {
            let dpi = TextScale::dpi(hwnd, None, None)?;
            let mut main_surface = Surface::new(dpi, false)?;
            let view = MainView::new(Layout {
                island: false,
                widget: true,
            })?;
            let full_cy = i32::try_from(main_surface.renderer.surface.height())?;
            let compact_cy = compact_dib_height(main_surface.scale, full_cy);
            assert_eq!(main_surface.size.cy, compact_cy);
            let greeting_frame = Frame {
                height: 147.0,
                ..Default::default()
            };
            main_surface.sync_dib_tier((&greeting_frame, &view), true)?;
            assert_eq!(main_surface.size.cy, full_cy);
            let compact_frame = Frame {
                height: 32.0,
                ..Default::default()
            };
            main_surface.sync_dib_tier((&compact_frame, &view), false)?;
            assert_eq!(main_surface.size.cy, compact_cy);
            assert!(main_surface.resized.get());
            Ok(())
        })();
        // SAFETY: Test owns this hidden popup HWND on the current thread.
        unsafe { DestroyWindow(hwnd) };
        res
    }
}
