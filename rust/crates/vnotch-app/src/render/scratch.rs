use super::layers::{
    blit_subimage, blur_rgba_layer, clear_rgba_clip, copy_subimage, reuse_rgba_scratch,
};
use super::sampling::{ArtworkColumn, ArtworkSample};
use super::viewport::{BackdropMask, Viewport};
use super::{WIDTH, byte};
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct RenderScratch {
    pub(super) pin_shape: [Vec<f64>; 1],
    pub(super) blur_scratch: Vec<u8>,
    pub(super) panel_scratch: RgbaImage,
    pub(super) panel_scratch_dirty: Option<Clip>,
    pub(super) patch_scratch: RgbaImage,
    pub(super) mask_scratch: Vec<u8>,
    pub(super) scaled_columns: Vec<Option<ArtworkSample>>,
    pub(super) sample_columns: Vec<[usize; 4]>,
    pub(super) artwork_columns: Vec<ArtworkColumn>,
}

impl RenderScratch {
    pub(super) fn new() -> Self {
        Self {
            pin_shape: [Vec::new()],
            blur_scratch: Vec::new(),
            panel_scratch: RgbaImage::new(0, 0),
            panel_scratch_dirty: None,
            patch_scratch: RgbaImage::new(0, 0),
            mask_scratch: Vec::new(),
            scaled_columns: Vec::new(),
            sample_columns: Vec::new(),
            artwork_columns: Vec::new(),
        }
    }

    pub(super) fn fill_backdrop_columns(
        &mut self,
        (scale, columns): (f64, std::ops::Range<u32>),
        mask: &BackdropMask,
        image_width: u32,
    ) -> &[ArtworkColumn] {
        let [x, _, width, _] = mask.rect;
        self.artwork_columns.clear();
        for col in columns {
            let sample_x = ((f64::from(col) + 0.5) / scale - x) / width;
            let dx = (sample_x - mask.center.0) / mask.radius;
            self.artwork_columns
                .push((dx * dx, ArtworkSample::new(sample_x, image_width)));
        }
        &self.artwork_columns
    }

    pub(super) fn fill_widget_columns(
        &mut self,
        (scale, cols): (f64, std::ops::Range<u32>),
        (x, width, iw_zoom): (f64, f64, f64),
        image_w: u32,
    ) {
        self.artwork_columns.clear();
        for col in cols {
            let u = ((f64::from(col) + 0.5) / scale - x) / width;
            let dx = (u - 0.75) / 0.55;
            let sample = ArtworkSample::new(0.5 + (u - 0.5) * width / iw_zoom, image_w);
            self.artwork_columns.push((dx * dx, sample));
        }
    }

    pub(super) fn cover_columns(
        &mut self,
        (scale, columns): (f64, std::ops::Range<u32>),
        (cx, sx, half, radius): (f64, f64, f64, f64),
        (width, source): (f64, u32),
    ) {
        self.artwork_columns.clear();
        let limit = width * 0.5 + 0.5 / (sx * scale);
        for col in columns {
            let dx = ((f64::from(col) + 0.5) / scale - cx) / sx;
            let x = (dx.abs() - half + radius).max(0.0);
            let sample = (dx.abs() < limit)
                .then(|| ArtworkSample::clamped(0.5 + dx / width, source))
                .flatten();
            self.artwork_columns.push((x * x, sample));
        }
    }

    pub(super) fn take_patch(&mut self, dims: (u32, u32)) -> RgbaImage {
        let mut layer = std::mem::replace(&mut self.patch_scratch, RgbaImage::new(0, 0));
        reuse_rgba_scratch(&mut layer, dims);
        layer
    }

    pub(super) fn prepare_panel(&mut self, (width, height): (u32, u32)) {
        if self.panel_scratch.dimensions() == (width, height) {
            if let Some(old) = self.panel_scratch_dirty.take() {
                clear_rgba_clip(&mut self.panel_scratch, old);
            } else {
                self.panel_scratch.as_mut().fill(0);
            }
        } else {
            self.panel_scratch = RgbaImage::new(width, height);
            self.panel_scratch_dirty = None;
        }
    }

    pub(super) fn trim_idle(&mut self, music_active: bool) {
        let col_limit = if music_active { 128 } else { 0 };
        if self.panel_scratch.as_raw().capacity() > 0 {
            self.panel_scratch = RgbaImage::new(0, 0);
            self.panel_scratch_dirty = None;
        }
        if self.patch_scratch.as_raw().capacity() > 0 {
            self.patch_scratch = RgbaImage::new(0, 0);
        }
        if self.blur_scratch.capacity() > 0 {
            self.blur_scratch = Vec::new();
        }
        if self.mask_scratch.capacity() > 0 {
            self.mask_scratch = Vec::new();
        }
        if self.sample_columns.capacity() > col_limit {
            self.sample_columns = Vec::new();
        }
        if self.artwork_columns.capacity() > col_limit {
            self.artwork_columns = Vec::new();
        }
        if self.scaled_columns.capacity() > 0 {
            self.scaled_columns = Vec::new();
        }
    }

    fn blur_handoff_patch(
        &mut self,
        (surface, viewport): (&mut RgbaImage, Viewport),
        clip: Clip,
        blur_dip: f64,
    ) {
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if blur_dip <= 0.25 || w == 0 || h == 0 {
            return;
        }
        let mut radii = [0; 3];
        let sigma = (blur_dip * viewport.scale) / 3.0;
        if vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
            && radii.iter().any(|&r| r > 0)
        {
            let mut patch = self.take_patch((w, h));
            copy_subimage(surface, clip, &mut patch);
            blur_rgba_layer(&mut patch, &mut self.blur_scratch, radii);
            blit_subimage(surface, (clip.left, clip.top), &patch);
            self.patch_scratch = patch;
        }
    }

    pub(super) fn apply_handoff(
        &mut self,
        (surface, viewport): (&mut RgbaImage, Viewport),
        frame: &Frame,
        (top, (alpha, blur_dip)): (f64, (f64, f64)),
    ) {
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        let clip = viewport.clip(left, top, (frame.width, frame.height));
        self.blur_handoff_patch((surface, viewport), clip, blur_dip);
        let gain = alpha.clamp(0.0, 1.0);
        if (gain - 1.0).abs() <= 1e-4 {
            return;
        }
        for y in clip.top..clip.bottom {
            for x in clip.left..clip.right {
                let px = surface.get_pixel_mut(x, y);
                for c in &mut px.0[..3] {
                    *c = byte(f64::from(*c) * gain);
                }
            }
        }
    }
}
