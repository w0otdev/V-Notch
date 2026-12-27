//! Pure-safe GPU UI primitive batching and draw-call coalescing (`#![forbid(unsafe_code)]`).
//!
//! Packs analytical SDF UI primitives (rounded rectangles, 3-stop vertical gradients,
//! glass pills/boxes, rounded rings, radial shadows/glows) and atlas-backed textured quads
//! into a flat, naturally aligned [`UiPrimitiveInstance`] buffer and coalesces them into
//! minimal instanced [`UiDrawBatch`] draw calls (typically 1–2 draw calls per UI frame).

use core::mem::{align_of, offset_of, size_of};

/// Sentinel `atlas_id` used for untextured analytical SDF primitives.
pub const NO_ATLAS: u32 = 0;

/// Default Gaussian falloff coefficient for radial glow/shadow primitives, matching
/// the CPU rasterizer (`exp(-2.6 * d * d) * (1 - d * d)^2`).
pub const DEFAULT_GLOW_FALLOFF: f32 = 2.6;

/// Primitive discriminant stored in [`UiPrimitiveInstance::kind`].
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPrimitiveKind {
    /// Solid-color rounded rectangle evaluated via analytical SDF.
    SolidRoundedRect = 0,
    /// Three-stop vertical gradient rounded rectangle evaluated via analytical SDF.
    GradientRoundedRect = 1,
    /// Liquid-glass pill with curved specular surface light and directional top rim.
    GlassPill = 2,
    /// Translucent glass box with dark interior shade and crisp inner rim highlight.
    GlassBox = 3,
    /// Stroked rounded-rectangle ring (`outer_sdf - inner_sdf`).
    RoundedRing = 4,
    /// Smooth radial shadow or ambient glow with configurable exponential falloff.
    RadialGlowShadow = 5,
    /// Atlas-backed textured quad (icon or glyph mask, premultiplied RGBA or R8 alpha).
    TexturedQuad = 6,
}

impl UiPrimitiveKind {
    /// Converts the primitive kind into its C ABI `u32` discriminant.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Reconstructs a [`UiPrimitiveKind`] from its raw `u32` discriminant.
    #[must_use]
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::SolidRoundedRect),
            1 => Some(Self::GradientRoundedRect),
            2 => Some(Self::GlassPill),
            3 => Some(Self::GlassBox),
            4 => Some(Self::RoundedRing),
            5 => Some(Self::RadialGlowShadow),
            6 => Some(Self::TexturedQuad),
            _ => None,
        }
    }

    /// Returns `true` when this primitive samples a bound atlas texture.
    #[must_use]
    pub const fn is_textured(self) -> bool {
        matches!(self, Self::TexturedQuad)
    }
}

/// Naturally aligned 128-byte POD instance uploaded to the D3D11 instanced SDF uber-shader.
///
/// Layout matches 8 consecutive `float4`/`uint4` slots (`TEXCOORD0..=TEXCOORD7`) with zero
/// implicit padding and 16-byte alignment (exact multiple of 64-byte cache lines).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(
    clippy::pub_underscore_fields,
    reason = "Explicit C/HLSL ABI alignment padding field required by 128-byte instance layout"
)]
pub struct UiPrimitiveInstance {
    /// Physical target pixel bounds `[left, top, right, bottom]`.
    pub rect: [f32; 4],
    /// Physical clip rectangle `[clip_left, clip_top, clip_right, clip_bottom]`.
    pub clip: [f32; 4],
    /// Packed geometry/style scalars: `[corner_radius_px, stroke_or_rim_width_px, aux_param, opacity]`.
    ///
    /// Meaning of `aux_param` (`radii_stroke[2]`):
    /// - `GlassPill` / `GlassBox`: rim highlight opacity (`0.0..=1.0`)
    /// - `RadialGlowShadow`: exponential falloff factor (defaults to [`DEFAULT_GLOW_FALLOFF`])
    /// - `TexturedQuad`: `0.0` for premultiplied RGBA/BGRA atlas, `1.0` for single-channel R8 alpha mask
    pub radii_stroke: [f32; 4],
    /// Primary straight-alpha RGBA color (`[r, g, b, a]` in `0.0..=1.0`).
    pub color0: [f32; 4],
    /// Secondary RGBA color (middle gradient stop or glass rim tint).
    pub color1: [f32; 4],
    /// Tertiary RGBA color (bottom gradient stop).
    pub color2: [f32; 4],
    /// Normalized atlas UV rectangle `[u0, v0, u1, v1]` for [`UiPrimitiveKind::TexturedQuad`].
    pub uv_rect: [f32; 4],
    /// Primitive discriminant matching [`UiPrimitiveKind`].
    pub kind: u32,
    /// Bound atlas texture identifier (`0` / [`NO_ATLAS`] for untextured SDF primitives).
    pub atlas_id: u32,
    /// Explicit alignment padding to keep the struct size at 128 bytes (2 cache lines).
    pub _pad: [u32; 2],
}

const _: () = assert!(size_of::<UiPrimitiveInstance>() == 128);
const _: () = assert!(align_of::<UiPrimitiveInstance>() == 16);
const _: () = assert!(offset_of!(UiPrimitiveInstance, rect) == 0);
const _: () = assert!(offset_of!(UiPrimitiveInstance, clip) == 16);
const _: () = assert!(offset_of!(UiPrimitiveInstance, radii_stroke) == 32);
const _: () = assert!(offset_of!(UiPrimitiveInstance, color0) == 48);
const _: () = assert!(offset_of!(UiPrimitiveInstance, color1) == 64);
const _: () = assert!(offset_of!(UiPrimitiveInstance, color2) == 80);
const _: () = assert!(offset_of!(UiPrimitiveInstance, uv_rect) == 96);
const _: () = assert!(offset_of!(UiPrimitiveInstance, kind) == 112);
const _: () = assert!(offset_of!(UiPrimitiveInstance, atlas_id) == 116);
const _: () = assert!(offset_of!(UiPrimitiveInstance, _pad) == 120);

impl Default for UiPrimitiveInstance {
    fn default() -> Self {
        Self {
            rect: [0.0; 4],
            clip: [0.0; 4],
            radii_stroke: [0.0; 4],
            color0: [0.0; 4],
            color1: [0.0; 4],
            color2: [0.0; 4],
            uv_rect: [0.0; 4],
            kind: UiPrimitiveKind::SolidRoundedRect.as_u32(),
            atlas_id: NO_ATLAS,
            _pad: [0; 2],
        }
    }
}

/// Contiguous slice of [`UiPrimitiveInstance`]s executed in one `DrawInstanced` GPU call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiDrawBatch {
    /// Zero-based starting instance index passed as `StartInstanceLocation`.
    pub first_instance: u32,
    /// Number of instances in this draw call passed as `InstanceCount`.
    pub instance_count: u32,
    /// Optional texture atlas identifier bound to pixel shader slot `t0` for this draw call.
    pub atlas_id: Option<u32>,
}

/// Compact summary counters for a recorded GPU UI batch frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiBatchStats {
    /// Total instanced draw calls emitted (`batches.len()`).
    pub draw_calls: u32,
    /// Total visible instances submitted across all batches.
    pub instance_count: u32,
    /// Number of zero-alpha, degenerate, or fully clipped primitives culled before GPU upload.
    pub culled_count: u32,
}

/// Converts an 8-bit sRGB `[r, g, b]` triplet and scalar alpha into normalized `[f32; 4]`.
#[must_use]
pub fn srgb_u8_to_f32(rgb: [u8; 3], alpha: f32) -> [f32; 4] {
    const INV_255: f32 = 1.0 / 255.0;
    [
        f32::from(rgb[0]) * INV_255,
        f32::from(rgb[1]) * INV_255,
        f32::from(rgb[2]) * INV_255,
        alpha.clamp(0.0, 1.0),
    ]
}

fn all_finite(values: [f32; 4]) -> bool {
    values.iter().all(|v| v.is_finite())
}

fn rect_is_valid(rect: [f32; 4]) -> bool {
    all_finite(rect) && rect[2] > rect[0] && rect[3] > rect[1]
}

fn rects_intersect(a: [f32; 4], b: [f32; 4]) -> bool {
    a[2] > b[0] && a[0] < b[2] && a[3] > b[1] && a[1] < b[3]
}

fn color_alpha_visible(color: [f32; 4]) -> bool {
    all_finite(color) && color[3] > 0.0
}

fn kind_is_visible(kind: UiPrimitiveKind, instance: &UiPrimitiveInstance) -> bool {
    match kind {
        UiPrimitiveKind::SolidRoundedRect | UiPrimitiveKind::RadialGlowShadow => {
            color_alpha_visible(instance.color0)
        }
        UiPrimitiveKind::GradientRoundedRect => {
            all_finite(instance.color0)
                && all_finite(instance.color1)
                && all_finite(instance.color2)
                && (instance.color0[3] > 0.0
                    || instance.color1[3] > 0.0
                    || instance.color2[3] > 0.0)
        }
        UiPrimitiveKind::GlassPill | UiPrimitiveKind::GlassBox => {
            all_finite(instance.color0)
                && all_finite(instance.color1)
                && (instance.color0[3] > 0.0 || instance.radii_stroke[2] > 0.0)
        }
        UiPrimitiveKind::RoundedRing => {
            instance.radii_stroke[1] > 0.0 && color_alpha_visible(instance.color0)
        }
        UiPrimitiveKind::TexturedQuad => {
            color_alpha_visible(instance.color0)
                && all_finite(instance.uv_rect)
                && (instance.uv_rect[2] - instance.uv_rect[0]).abs() > 0.0
                && (instance.uv_rect[3] - instance.uv_rect[1]).abs() > 0.0
        }
    }
}

fn instance_is_visible(instance: &UiPrimitiveInstance) -> bool {
    if !rect_is_valid(instance.rect)
        || !rect_is_valid(instance.clip)
        || !rects_intersect(instance.rect, instance.clip)
        || !all_finite(instance.radii_stroke)
        || instance.radii_stroke[3] <= 0.0
    {
        return false;
    }
    UiPrimitiveKind::from_u32(instance.kind).is_some_and(|kind| kind_is_visible(kind, instance))
}

/// Reusable per-frame GPU UI batcher that culls invisible primitives and coalesces
/// analytical SDF shapes + atlas quads into 1–2 instanced draw calls.
///
/// Calling [`Self::clear`] resets the active instance/batch slices while retaining
/// underlying `Vec` allocations so steady-state frames perform zero heap reallocations.
#[derive(Clone, Debug, Default)]
pub struct UiBatchBuilder {
    instances: Vec<UiPrimitiveInstance>,
    batches: Vec<UiDrawBatch>,
    culled_count: u32,
}

impl UiBatchBuilder {
    /// Creates an empty batch builder with zero initial capacity.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            instances: Vec::new(),
            batches: Vec::new(),
            culled_count: 0,
        }
    }

    /// Creates an empty batch builder with pre-allocated instance and batch capacities.
    #[must_use]
    pub fn with_capacity(instance_cap: usize, batch_cap: usize) -> Self {
        Self {
            instances: Vec::with_capacity(instance_cap),
            batches: Vec::with_capacity(batch_cap),
            culled_count: 0,
        }
    }

    /// Resets recorded instances and batches for the next frame while keeping allocated
    /// heap capacity intact (zero steady-state allocations).
    pub fn clear(&mut self) {
        self.instances.clear();
        self.batches.clear();
        self.culled_count = 0;
    }

    /// Validates, culls, and appends a raw [`UiPrimitiveInstance`], coalescing it into the
    /// active [`UiDrawBatch`] whenever compatible.
    ///
    /// Coalescing rules (preserving exact painter's submission order):
    /// - Consecutive untextured SDF primitives coalesce into one `atlas_id: None` batch.
    /// - Once an atlas batch (`atlas_id: Some(id)`) is open, both matching `TexturedQuad`s
    ///   for `id` AND subsequent untextured SDF primitives piggyback in that same draw call
    ///   (the uber-shader ignores the bound atlas for non-textured kinds), keeping interleaved
    ///   button + glyph frames at `<= 2` draw calls without altering Z-order.
    ///
    /// Returns `true` if the primitive was retained, or `false` if culled.
    pub fn push(&mut self, instance: UiPrimitiveInstance) -> bool {
        if !instance_is_visible(&instance) {
            self.culled_count = self.culled_count.saturating_add(1);
            return false;
        }
        let Ok(first_instance) = u32::try_from(self.instances.len()) else {
            self.culled_count = self.culled_count.saturating_add(1);
            return false;
        };

        let required_atlas = if instance.kind == UiPrimitiveKind::TexturedQuad.as_u32() {
            Some(instance.atlas_id)
        } else {
            None
        };

        self.instances.push(instance);

        match self.batches.last_mut() {
            Some(last) if required_atlas.is_none() || last.atlas_id == required_atlas => {
                last.instance_count = last.instance_count.saturating_add(1);
            }
            _ => {
                self.batches.push(UiDrawBatch {
                    first_instance,
                    instance_count: 1,
                    atlas_id: required_atlas,
                });
            }
        }
        true
    }

    /// Appends a solid-color rounded rectangle primitive.
    pub fn push_solid_rounded_rect(
        &mut self,
        (rect, clip): ([f32; 4], [f32; 4]),
        (radius, opacity): (f32, f32),
        color: [f32; 4],
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [radius.max(0.0), 0.0, 0.0, opacity.clamp(0.0, 1.0)],
            color0: color,
            kind: UiPrimitiveKind::SolidRoundedRect.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends a 3-stop vertical gradient rounded rectangle primitive (`top`, `middle`, `bottom`).
    pub fn push_gradient_rounded_rect(
        &mut self,
        (rect, clip): ([f32; 4], [f32; 4]),
        (radius, opacity): (f32, f32),
        colors: ([f32; 4], [f32; 4], [f32; 4]),
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [radius.max(0.0), 0.0, 0.0, opacity.clamp(0.0, 1.0)],
            color0: colors.0,
            color1: colors.1,
            color2: colors.2,
            kind: UiPrimitiveKind::GradientRoundedRect.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends a curved liquid-glass pill with directional surface specular and top rim highlight.
    pub fn push_glass_pill(
        &mut self,
        (rect, clip): ([f32; 4], [f32; 4]),
        (radius, rim_width, opacity): (f32, f32, f32),
        (base_color, rim_opacity): ([f32; 4], f32),
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [
                radius.max(0.0),
                rim_width.max(0.0),
                rim_opacity.clamp(0.0, 1.0),
                opacity.clamp(0.0, 1.0),
            ],
            color0: base_color,
            color1: [1.0, 1.0, 1.0, 1.0],
            kind: UiPrimitiveKind::GlassPill.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends a translucent glass box with dark tint fill and inner rim stroke.
    pub fn push_glass_box(
        &mut self,
        (rect, clip): ([f32; 4], [f32; 4]),
        (radius, rim_width, opacity): (f32, f32, f32),
        (shade_alpha, rim_alpha): (f32, f32),
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [
                radius.max(0.0),
                rim_width.max(0.0),
                rim_alpha.clamp(0.0, 1.0),
                opacity.clamp(0.0, 1.0),
            ],
            color0: [0.0, 0.0, 0.0, shade_alpha.clamp(0.0, 1.0)],
            color1: [1.0, 1.0, 1.0, 1.0],
            kind: UiPrimitiveKind::GlassBox.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends an analytical rounded-rectangle ring outline.
    pub fn push_rounded_ring(
        &mut self,
        (rect, clip): ([f32; 4], [f32; 4]),
        (radius, stroke_width, opacity): (f32, f32, f32),
        color: [f32; 4],
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [
                radius.max(0.0),
                stroke_width.max(0.0),
                0.0,
                opacity.clamp(0.0, 1.0),
            ],
            color0: color,
            kind: UiPrimitiveKind::RoundedRing.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends a smooth circular radial glow or drop shadow centered at `center`.
    pub fn push_radial_glow(
        &mut self,
        (center, radius, clip): ([f32; 2], f32, [f32; 4]),
        color: [f32; 4],
        (falloff, opacity): (f32, f32),
    ) -> bool {
        if !radius.is_finite() || radius <= 0.0 {
            self.culled_count = self.culled_count.saturating_add(1);
            return false;
        }
        let rect = [
            center[0] - radius,
            center[1] - radius,
            center[0] + radius,
            center[1] + radius,
        ];
        let eff_falloff = if falloff.is_finite() && falloff > 0.0 {
            falloff
        } else {
            DEFAULT_GLOW_FALLOFF
        };
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [radius, 0.0, eff_falloff, opacity.clamp(0.0, 1.0)],
            color0: color,
            kind: UiPrimitiveKind::RadialGlowShadow.as_u32(),
            atlas_id: NO_ATLAS,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Appends an atlas-backed textured quad (premultiplied RGBA/BGRA atlas when
    /// `is_alpha_mask == false`, or single-channel R8 glyph/icon mask when `true`).
    pub fn push_textured_quad(
        &mut self,
        (rect, clip, uv_rect): ([f32; 4], [f32; 4], [f32; 4]),
        tint: [f32; 4],
        (atlas_id, is_alpha_mask, opacity): (u32, bool, f32),
    ) -> bool {
        self.push(UiPrimitiveInstance {
            rect,
            clip,
            radii_stroke: [
                0.0,
                0.0,
                if is_alpha_mask { 1.0 } else { 0.0 },
                opacity.clamp(0.0, 1.0),
            ],
            color0: tint,
            uv_rect,
            kind: UiPrimitiveKind::TexturedQuad.as_u32(),
            atlas_id,
            ..UiPrimitiveInstance::default()
        })
    }

    /// Returns the flat instance slice ready for single-`Map` GPU buffer upload.
    #[must_use]
    pub fn instances(&self) -> &[UiPrimitiveInstance] {
        &self.instances
    }

    /// Returns the coalesced instanced draw batches for this frame.
    #[must_use]
    pub fn batches(&self) -> &[UiDrawBatch] {
        &self.batches
    }

    /// Returns the total number of visible primitives recorded in this frame.
    #[must_use]
    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    /// Returns the total number of GPU `DrawInstanced` calls required for this frame.
    #[must_use]
    pub fn draw_call_count(&self) -> usize {
        self.batches.len()
    }

    /// Returns how many primitives were culled in this frame.
    #[must_use]
    pub const fn culled_count(&self) -> u32 {
        self.culled_count
    }

    /// Returns `true` when no visible primitives have been recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Returns the retained heap capacity of the instance buffer.
    #[must_use]
    pub fn instance_capacity(&self) -> usize {
        self.instances.capacity()
    }

    /// Returns the retained heap capacity of the draw-batch buffer.
    #[must_use]
    pub fn batch_capacity(&self) -> usize {
        self.batches.capacity()
    }

    /// Returns summary statistics (`draw_calls`, `instance_count`, `culled_count`).
    #[must_use]
    pub fn stats(&self) -> UiBatchStats {
        UiBatchStats {
            draw_calls: u32::try_from(self.batches.len()).unwrap_or(u32::MAX),
            instance_count: u32::try_from(self.instances.len()).unwrap_or(u32::MAX),
            culled_count: self.culled_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_CLIP: [f32; 4] = [0.0, 0.0, 1920.0, 1080.0];

    fn push_button_card(builder: &mut UiBatchBuilder, index: u16) {
        let (x, y) = (
            f32::from(index % 20) * 80.0 + 16.0,
            f32::from(index / 20) * 48.0 + 16.0,
        );
        let rect = [x, y, x + 72.0, y + 36.0];
        let inner = [x + 4.0, y + 4.0, x + 68.0, y + 32.0];
        let glyph = [x + 12.0, y + 10.0, x + 60.0, y + 26.0];
        let grad = (
            [0.2, 0.3, 0.5, 0.6],
            [0.15, 0.25, 0.45, 0.6],
            [0.1, 0.15, 0.3, 0.6],
        );
        let base = srgb_u8_to_f32([28, 30, 36], 0.92);
        assert!(builder.push_radial_glow(
            ([x + 36.0, y + 20.0], 28.0, FULL_CLIP),
            [0.0, 0.0, 0.0, 0.45],
            (DEFAULT_GLOW_FALLOFF, 1.0)
        ));
        assert!(builder.push_glass_pill((rect, FULL_CLIP), (18.0, 1.25, 1.0), (base, 0.85)));
        assert!(builder.push_gradient_rounded_rect((inner, FULL_CLIP), (12.0, 1.0), grad));
        assert!(builder.push_rounded_ring(
            (rect, FULL_CLIP),
            (18.0, 1.0, 1.0),
            [1.0, 1.0, 1.0, 0.25]
        ));
        assert!(builder.push_textured_quad(
            (glyph, FULL_CLIP, [0.0, 0.0, 0.25, 0.25]),
            [1.0; 4],
            (1, true, 1.0)
        ));
    }

    fn emit_sdf_grid(builder: &mut UiBatchBuilder, count: u16) {
        for i in 0..count {
            let (x, y) = (f32::from(i % 50) * 32.0, f32::from(i / 50) * 24.0);
            let rect = [x, y, x + 28.0, y + 20.0];
            match i % 3 {
                0 => builder.push_solid_rounded_rect(
                    (rect, FULL_CLIP),
                    (6.0, 1.0),
                    [0.2, 0.4, 0.8, 1.0],
                ),
                1 => builder.push_glass_box((rect, FULL_CLIP), (6.0, 1.0, 1.0), (0.35, 0.22)),
                _ => builder.push_rounded_ring(
                    (rect, FULL_CLIP),
                    (6.0, 1.5, 1.0),
                    [1.0, 1.0, 1.0, 0.5],
                ),
            };
        }
    }

    fn emit_two_thousand_split(builder: &mut UiBatchBuilder, atlas_id: u32) {
        emit_sdf_grid(builder, 1500);
        for i in 0_u16..500 {
            let (x, y) = (f32::from(i % 25) * 20.0, f32::from(i / 25) * 20.0);
            let rect = [x, y, x + 16.0, y + 16.0];
            builder.push_textured_quad(
                (rect, FULL_CLIP, [0.0, 0.0, 0.125, 0.125]),
                [1.0; 4],
                (atlas_id, true, 1.0),
            );
        }
    }

    #[test]
    fn instance_layout_is_128_byte_aligned_pod() {
        assert_eq!(size_of::<UiPrimitiveInstance>(), 128);
        assert_eq!(align_of::<UiPrimitiveInstance>(), 16);
        assert_eq!(size_of::<UiPrimitiveInstance>() % 64, 0);
        let default = UiPrimitiveInstance::default();
        assert_eq!(default.kind, UiPrimitiveKind::SolidRoundedRect.as_u32());
        assert_eq!(default.atlas_id, NO_ATLAS);
    }

    #[test]
    fn culls_zero_alpha_and_clipped_primitives() {
        let mut b = UiBatchBuilder::new();
        let r = [10.0, 10.0, 50.0, 50.0];
        let clipped_cases = [
            ([200.0, 10.0, 260.0, 40.0], [0.0, 0.0, 200.0, 100.0]),
            ([0.0, 0.0, 20.0, 20.0], [20.0, 0.0, 100.0, 100.0]),
            ([10.0, 10.0, 10.0, 50.0], FULL_CLIP),
            ([f32::NAN, 10.0, 50.0, 50.0], FULL_CLIP),
        ];
        assert!(!b.push_solid_rounded_rect((r, FULL_CLIP), (8.0, 0.0), [1.0; 4]));
        assert!(!b.push_solid_rounded_rect((r, FULL_CLIP), (8.0, 1.0), [1.0, 0.5, 0.2, 0.0]));
        for case in clipped_cases {
            assert!(!b.push_solid_rounded_rect(case, (4.0, 1.0), [1.0; 4]));
        }
        assert!(!b.push_rounded_ring((r, FULL_CLIP), (8.0, 0.0, 1.0), [1.0; 4]));
        assert!(!b.push_radial_glow(
            ([40.0, 40.0], 0.0, FULL_CLIP),
            [1.0; 4],
            (DEFAULT_GLOW_FALLOFF, 1.0)
        ));
        assert!(!b.push_textured_quad(
            (r, FULL_CLIP, [0.25, 0.25, 0.25, 0.5]),
            [1.0; 4],
            (1, true, 1.0)
        ));
        assert!(b.is_empty());
        assert_eq!(b.draw_call_count(), 0);
        assert_eq!(b.culled_count(), 9);
    }

    #[test]
    fn two_thousand_mixed_primitives_collapse_into_at_most_two_draw_calls() {
        let mut builder = UiBatchBuilder::with_capacity(2048, 4);
        for i in 0_u16..400 {
            push_button_card(&mut builder, i);
        }
        let stats = builder.stats();
        assert_eq!(stats.instance_count, 2000);
        assert!(
            stats.draw_calls <= 2,
            "expected <= 2 draw calls, got {}",
            stats.draw_calls
        );
        assert_eq!(builder.batches().len(), 2);
        assert_eq!(builder.batches()[0].atlas_id, None);
        assert_eq!(builder.batches()[1].atlas_id, Some(1));
        let batched_total: u32 = builder.batches().iter().map(|b| b.instance_count).sum();
        assert_eq!(batched_total, 2000);
    }

    #[test]
    fn sequential_sdf_then_atlas_uses_two_batches_and_pure_sdf_uses_one() {
        let mut builder = UiBatchBuilder::new();
        for i in 0_u16..500 {
            let x = f32::from(i % 25) * 32.0;
            let y = f32::from(i / 25) * 24.0;
            builder.push_solid_rounded_rect(
                ([x, y, x + 28.0, y + 20.0], FULL_CLIP),
                (6.0, 1.0),
                [0.2, 0.4, 0.8, 1.0],
            );
        }
        assert_eq!(builder.draw_call_count(), 1);
        assert_eq!(builder.batches()[0].atlas_id, None);

        builder.clear();
        emit_two_thousand_split(&mut builder, 7);
        assert_eq!(builder.instance_count(), 2000);
        assert_eq!(builder.draw_call_count(), 2);
        assert_eq!(
            builder.batches()[0],
            UiDrawBatch {
                first_instance: 0,
                instance_count: 1500,
                atlas_id: None
            }
        );
        assert_eq!(
            builder.batches()[1],
            UiDrawBatch {
                first_instance: 1500,
                instance_count: 500,
                atlas_id: Some(7)
            }
        );
    }

    #[test]
    fn clear_retains_capacity_with_zero_steady_state_reallocations() {
        let mut builder = UiBatchBuilder::new();
        emit_two_thousand_split(&mut builder, 1);
        let inst_ptr = builder.instances().as_ptr();
        let inst_cap = builder.instance_capacity();
        let batch_ptr = builder.batches().as_ptr();
        let batch_cap = builder.batch_capacity();

        for _ in 0..16 {
            builder.clear();
            emit_two_thousand_split(&mut builder, 1);
            assert_eq!(builder.instances().as_ptr(), inst_ptr);
            assert_eq!(builder.instance_capacity(), inst_cap);
            assert_eq!(builder.batches().as_ptr(), batch_ptr);
            assert_eq!(builder.batch_capacity(), batch_cap);
            assert_eq!(builder.instance_count(), 2000);
            assert_eq!(builder.draw_call_count(), 2);
        }
    }
}
