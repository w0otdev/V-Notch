use super::shadow::{GlassShadow, ShadowRow, radial_glow};
use super::{WIDTH, byte};
use crate::motion::Frame;

pub(super) struct GlassRowGeom<'a> {
    outer_margin: f64,
    surface_w: u32,
    columns: &'a std::ops::Range<u32>,
    box_span: (u32, u32),
}

impl<'a> GlassRowGeom<'a> {
    pub(super) fn new(
        frame_w: f64,
        (scale, center, surface_w): (f64, f64, u32),
        columns: &'a std::ops::Range<u32>,
    ) -> Self {
        let outer_margin = 0.5 / scale + 1e-4;
        let outer_half = frame_w * 0.5 + outer_margin;
        let box_l = crate::canvas::pixel_bound(((center - outer_half) * scale).floor())
            .clamp(columns.start, columns.end);
        let box_r = crate::canvas::pixel_bound(((center + outer_half) * scale).ceil())
            .clamp(box_l, columns.end);
        Self {
            outer_margin,
            surface_w,
            columns,
            box_span: (box_l, box_r),
        }
    }
}

pub(super) fn glass_shell_row(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (y, geom): (f64, &GlassRowGeom<'_>),
) {
    let (scale, center, frame) = (profile.scale, f64::from(WIDTH) * 0.5, profile.frame);
    let cols = geom.columns;
    if y < -geom.outer_margin || y > frame.height + geom.outer_margin {
        let span = &mut line[cols.start as usize..cols.end as usize];
        glass_shell_exterior_shadow(span, profile, shade, (cols.start, scale, center));
        return;
    }
    let (in_l, in_r) = glass_shell_inner_span(frame, profile.island_t, (y, scale), cols);
    let (edge_l, edge_r) = (geom.box_span.0.min(in_l), geom.box_span.1.max(in_r));
    glass_shell_exterior_shadow(
        &mut line[cols.start as usize..edge_l as usize],
        profile,
        shade,
        (cols.start, scale, center),
    );
    for col in (edge_l..in_l).chain(in_r..edge_r) {
        let x = (f64::from(col) + 0.5) / scale - center;
        let px = image::Pixel::from_slice_mut(&mut line[col as usize]);
        profile.composite_pixel(px, shade, (x, y));
    }
    glass_shell_interior(
        &mut line[in_l as usize..in_r as usize],
        frame,
        (in_l, geom.surface_w, y, scale),
    );
    glass_shell_exterior_shadow(
        &mut line[edge_r as usize..cols.end as usize],
        profile,
        shade,
        (edge_r, scale, center),
    );
}

fn paint_glass_exterior_span(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    band: &ShadowRow,
    (start_col, inv_scale, center, outer_limit): (u32, f64, f64, f64),
) {
    for (i, px) in line.iter_mut().enumerate() {
        let col = start_col + u32::try_from(i).unwrap_or(0);
        let x = (f64::from(col) + 0.5) * inv_scale - center;
        let alpha = if x.abs() >= outer_limit {
            0.0
        } else {
            profile.opacity(band, x)
        };
        *px = [0, 0, 0, byte(255.0 * alpha)];
    }
}

fn flat_shadow_span(
    (start_col, end_col): (u32, u32),
    (flat_limit, center, scale): (f64, f64, f64),
) -> (u32, u32) {
    if flat_limit <= 0.0 {
        return (start_col, start_col);
    }
    let fl = crate::canvas::pixel_bound(((center - flat_limit) * scale).ceil())
        .clamp(start_col, end_col);
    let fr = crate::canvas::pixel_bound(((center + flat_limit) * scale - 1.0).floor())
        .clamp(fl, end_col);
    (fl, fr)
}

fn glass_shell_exterior_shadow(
    line: &mut [[u8; 4]],
    profile: &GlassShadow<'_>,
    shade: Option<&ShadowRow>,
    (start_col, scale, center): (u32, f64, f64),
) {
    if line.is_empty() {
        return;
    }
    let Some(band) = shade else {
        line.fill([0, 0, 0, 0]);
        return;
    };
    let (inv_scale, half_w) = (1.0 / scale, profile.frame.width * 0.5);
    let flat_limit = half_w - (24.0 + band.radius) / profile.normalization;
    let flat_alpha =
        byte(255.0 * (band.full_opacity * profile.strength / 0.6 - 1.0 / 255.0).max(0.0));
    let outer_limit = half_w + band.outer_edge / profile.normalization;
    let end_col = start_col + u32::try_from(line.len()).unwrap_or(0);
    let (flat_l, flat_r) = flat_shadow_span((start_col, end_col), (flat_limit, center, scale));
    let (left_len, mid_len) = ((flat_l - start_col) as usize, (flat_r - flat_l) as usize);
    paint_glass_exterior_span(
        &mut line[..left_len],
        profile,
        band,
        (start_col, inv_scale, center, outer_limit),
    );
    if mid_len > 0 {
        line[left_len..left_len + mid_len].fill([0, 0, 0, flat_alpha]);
    }
    paint_glass_exterior_span(
        &mut line[left_len + mid_len..],
        profile,
        band,
        (flat_r, inv_scale, center, outer_limit),
    );
}

fn glass_shell_inner_span(
    frame: &Frame,
    island_t: f64,
    (y, scale): (f64, f64),
    columns: &std::ops::Range<u32>,
) -> (u32, u32) {
    let margin = 0.5 / scale + 1e-4;
    if y < margin || y > frame.height - margin {
        return (columns.end, columns.end);
    }
    let bx = frame.width * 0.5;
    let by = frame.height * 0.5;
    let radius = frame.radius.min(bx.min(by));
    let top_r = radius * island_t.clamp(0.0, 1.0);
    let corner_row = y < top_r || y > frame.height - radius;
    let h_margin = if corner_row {
        radius.max(margin)
    } else {
        margin
    };
    let inner_half = (bx - h_margin).max(0.0);
    if inner_half <= 0.0 {
        return (columns.end, columns.end);
    }
    let center = f64::from(WIDTH) * 0.5;
    let left = crate::canvas::pixel_bound(((center - inner_half) * scale).ceil())
        .clamp(columns.start, columns.end);
    let right = crate::canvas::pixel_bound(((center + inner_half) * scale - 1.0).floor())
        .clamp(left, columns.end);
    (left, right)
}

fn glass_shell_interior_no_glow(line: &mut [[u8; 4]]) {
    for px in line {
        if px[3] != 255 {
            px[3] = px[3].max(px[0]).max(px[1]).max(px[2]);
        }
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Table indices 0..=255 fit losslessly in f64"
)]
const ONE_MINUS_OVER_255: [f64; 256] = {
    let mut table = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = 1.0 - (i as f64) / 255.0;
        i += 1;
    }
    table
};

#[inline]
fn apply_glass_glow(px: &mut [u8; 4], glow: f64) {
    if px[3] == 255 {
        let [r, g, b, _] = *px;
        px[0] = byte(f64::from(r) + ONE_MINUS_OVER_255[usize::from(r)] * glow);
        px[1] = byte(f64::from(g) + ONE_MINUS_OVER_255[usize::from(g)] * glow);
        px[2] = byte(f64::from(b) + ONE_MINUS_OVER_255[usize::from(b)] * glow);
    } else if *px == [0; 4] {
        let g = byte(glow);
        *px = [g, g, g, g];
    } else {
        let [r, g, b, a] = *px;
        let ink = a.max(r).max(g).max(b);
        let face = crate::motion::mix(f64::from(ink), 255.0, glow / 255.0) / 255.0;
        px[0] = byte(f64::from(r) + ONE_MINUS_OVER_255[usize::from(r)] * glow);
        px[1] = byte(f64::from(g) + ONE_MINUS_OVER_255[usize::from(g)] * glow);
        px[2] = byte(f64::from(b) + ONE_MINUS_OVER_255[usize::from(b)] * glow);
        px[3] = byte(255.0 * face);
    }
}

fn apply_glass_glow_span(
    active: &mut [[u8; 4]],
    (glow_l, glow_r, surface_w): (u32, u32, u32),
    glow_at: impl Fn(u32) -> f64,
    symmetric_grid: bool,
) {
    if symmetric_grid {
        let sym_l = glow_l.max(surface_w.saturating_sub(glow_r));
        let sym_r = glow_r.min(surface_w.saturating_sub(glow_l));
        if sym_l < sym_r {
            let (head, rest) = active.split_at_mut((sym_l - glow_l) as usize);
            let (body, tail) = rest.split_at_mut((sym_r - sym_l) as usize);
            for (i, px) in head.iter_mut().enumerate() {
                apply_glass_glow(px, glow_at(glow_l + u32::try_from(i).unwrap_or(0)));
            }
            let (left_half, right_half) = body.split_at_mut(body.len() / 2);
            for (i, (lp, rp)) in left_half
                .iter_mut()
                .zip(right_half.iter_mut().rev())
                .enumerate()
            {
                let glow = glow_at(sym_l + u32::try_from(i).unwrap_or(0));
                apply_glass_glow(lp, glow);
                apply_glass_glow(rp, glow);
            }
            for (i, px) in tail.iter_mut().enumerate() {
                apply_glass_glow(px, glow_at(sym_r + u32::try_from(i).unwrap_or(0)));
            }
            return;
        }
    }
    for (i, px) in active.iter_mut().enumerate() {
        apply_glass_glow(px, glow_at(glow_l + u32::try_from(i).unwrap_or(0)));
    }
}

fn glass_shell_interior(
    line: &mut [[u8; 4]],
    frame: &Frame,
    (start_col, surface_w, y, scale): (u32, u32, f64, f64),
) {
    let dy = y / (frame.height * 1.1);
    let dy2 = dy * dy;
    if line.is_empty() || frame.glow == 0.0 || dy2 >= 1.0 {
        glass_shell_interior_no_glow(line);
        return;
    }
    let (rx, center) = (frame.width * 0.9, f64::from(WIDTH) * 0.5);
    let max_x = rx * (1.0 - dy2).sqrt();
    let end_col = start_col + u32::try_from(line.len()).unwrap_or(0);
    let glow_l =
        crate::canvas::pixel_bound(((center - max_x) * scale).floor()).clamp(start_col, end_col);
    let glow_r =
        crate::canvas::pixel_bound(((center + max_x) * scale).ceil()).clamp(glow_l, end_col);
    let (l_len, r_off) = ((glow_l - start_col) as usize, (glow_r - start_col) as usize);
    glass_shell_interior_no_glow(&mut line[..l_len]);
    glass_shell_interior_no_glow(&mut line[r_off..]);
    let active = &mut line[l_len..r_off];
    if active.is_empty() {
        return;
    }
    let glow_at = |col: u32| {
        let dx = ((f64::from(col) + 0.5) / scale - center) / rx;
        let r2 = dx * dx + dy2;
        if r2 >= 1.0 {
            0.0
        } else {
            radial_glow(frame.glow, r2.sqrt())
        }
    };
    let sym = surface_w.is_multiple_of(2)
        && (f64::from(surface_w) - f64::from(WIDTH) * scale).abs() < f64::EPSILON;
    apply_glass_glow_span(active, (glow_l, glow_r, surface_w), glow_at, sym);
}
