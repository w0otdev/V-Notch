//! `SectionHeroIcon` paths from SettingsWindow.xaml, flattened in the 56-unit
//! `MorphingSettingsIcon` viewport at 0.1 DIP tolerance. The source asset holds
//! only outlines, never animation frames.
use super::{Result, SECTIONS, Section, Target, WHITE};
use crate::motion::progress;
use vnotch_core::foundation::math::{
    MorphComputeInput, MorphSampleInput, morph_compute_points, morph_sample_contour,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retargeting_an_almost_collapsed_contour_keeps_the_other_paths() -> Result<()> {
        let mut icon = HeaderIcon::new()?;
        icon.select(Some(Section::Behavior), Some(Section::Devices))?;
        icon.advance(DURATION - 0.000_001)?;
        assert!(icon.moving());
        icon.select(Some(Section::Devices), Some(Section::System))?;
        assert_eq!(icon.from.len(), 1);
        icon.advance(DURATION)?;
        assert!(!icon.moving());
        Ok(())
    }

    #[test]
    fn interrupted_morph_uses_the_live_outline_and_ends_on_the_new_icon() -> Result<()> {
        let mut icon = HeaderIcon::new()?;
        icon.select(Some(Section::Appearance), Some(Section::Privacy))?;
        icon.advance(0.125)?;
        let mid = icon.current.clone();
        assert_ne!(mid, icon.shapes[Section::Appearance as usize]);
        assert_ne!(mid, icon.shapes[Section::Privacy as usize]);
        icon.select(Some(Section::Privacy), Some(Section::Behavior))?;
        assert_eq!(icon.current, mid);
        icon.advance(0.420)?;
        assert!(icon.current.is_empty());
        assert!(!icon.moving());
        Ok(())
    }
}

const SAMPLES: usize = 96;
const DURATION: f64 = 0.420;
type Path = Vec<Vec<f64>>;

// SettingsWindow.xaml paths flattened at 0.07 DIP, including the widened restart stroke.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct UpdateIcons {
    pub report_bug: Path,
    pub request_feature: Path,
    pub discussion: Path,
    pub clear_cache: Path,
    pub restart: Path,
    pub eye_open: Path,
    pub eye_closed: Path,
}

#[derive(Clone, Copy)]
pub(super) enum FillRule {
    NonZero,
    EvenOdd,
}

pub(super) struct HeaderIcon {
    shapes: Vec<Path>,
    searching: Path,
    from: Vec<Contour>,
    to: Vec<Contour>,
    current: Path,
    elapsed: f64,
}

struct Contour {
    points: [f64; SAMPLES * 2],
    center: (f64, f64),
    area: f64,
}

fn contours(shape: &Path) -> Result<Vec<Contour>> {
    let mut result = Vec::with_capacity(shape.len());
    for points in shape {
        let mut sampled = [0.0; SAMPLES * 2];
        let stats = match morph_sample_contour(
            &MorphSampleInput {
                raw_xy: points,
                matrix6: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                is_closed: true,
                sample_count: SAMPLES,
            },
            &mut sampled,
        ) {
            Ok(stats) => stats,
            // A disappearing path can already be a point on the last tick.
            // MorphingSettingsIcon.Sample skips only that contour.
            Err(vnotch_core::VnCoreError::Failure(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        result.push(Contour {
            points: sampled,
            center: (stats.center_x, stats.center_y),
            area: stats.bbox_area,
        });
    }
    result.sort_by(|a, b| b.area.total_cmp(&a.area));
    Ok(result)
}

impl HeaderIcon {
    pub(super) fn new() -> Result<Self> {
        let mut paths: std::collections::BTreeMap<String, Path> =
            serde_json::from_str(include_str!("settings-header.json"))?;
        let mut shapes = Vec::with_capacity(SECTIONS.len());
        for (section, _) in SECTIONS {
            let outline = paths
                .remove(&format!("{section:?}"))
                .ok_or("Missing section icon")?;
            shapes.push(outline);
        }
        Ok(Self {
            shapes,
            searching: paths.remove("Searching").ok_or("Missing search icon")?,
            from: Vec::new(),
            to: Vec::new(),
            current: Vec::new(),
            elapsed: DURATION,
        })
    }

    fn shape(&self, section: Option<Section>) -> &Path {
        section.map_or(&self.searching, |section| &self.shapes[section as usize])
    }

    pub(super) fn select(
        &mut self,
        previous: Option<Section>,
        next: Option<Section>,
    ) -> Result<()> {
        if !self.moving() {
            self.current = self.shape(previous).clone();
        }
        self.from = contours(&self.current)?;
        self.to = contours(self.shape(next))?;
        self.elapsed = 0.0;
        Ok(())
    }

    pub(super) fn moving(&self) -> bool {
        self.elapsed < DURATION
    }

    pub(super) fn finish(&mut self) {
        self.elapsed = DURATION;
        self.current.clear();
        self.current.shrink_to_fit();
        self.from.clear();
        self.from.shrink_to_fit();
        self.to.clear();
        self.to.shrink_to_fit();
    }

    pub(super) fn advance(&mut self, seconds: f64) -> Result<()> {
        if !self.moving() || seconds <= 0.0 {
            return Ok(());
        }
        self.elapsed += seconds;
        if self.elapsed >= DURATION {
            self.finish();
            return Ok(());
        }
        let eased = 1.0 - (1.0 - progress(self.elapsed, DURATION)).powi(3);
        self.current
            .resize_with(self.from.len().max(self.to.len()), Vec::new);
        for (index, points) in self.current.iter_mut().enumerate() {
            let from = self.from.get(index);
            let to = self.to.get(index);
            let center = from.or(to).ok_or("Empty section contour")?.center;
            points.resize(SAMPLES * 2, 0.0);
            morph_compute_points(
                &MorphComputeInput {
                    from_xy: from.map(|c| c.points.as_slice()),
                    to_xy: to.map(|c| c.points.as_slice()),
                    center,
                    progress: eased,
                    sample_count: SAMPLES,
                },
                points,
            )?;
        }
        Ok(())
    }

    pub(super) fn draw(&self, target: &mut Target<'_>, section: Option<Section>) {
        let shape = if self.moving() {
            &self.current
        } else {
            self.shape(section)
        };
        paint(
            target,
            shape,
            (247.0, 39.0),
            (30.0, 56.0, WHITE, FillRule::NonZero),
        );
    }
}

fn scanline(shape: &[Vec<f64>], y: f64, (left, unit): (f64, f64), crossings: &mut Vec<(f64, i32)>) {
    crossings.clear();
    for path in shape {
        let vertices = path.as_chunks::<2>().0;
        let Some(&[mut ax, mut ay]) = vertices.last() else {
            continue;
        };
        for &[bx, by] in vertices {
            if (ay > y) != (by > y) {
                let x = ax + (bx - ax) * (y - ay) / (by - ay);
                crossings.push((left + x * unit, if by > ay { 1 } else { -1 }));
            }
            (ax, ay) = (bx, by);
        }
    }
    crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
}

fn cover_scanline(
    alpha: &mut [f64],
    (x0, x1): (u32, u32),
    crossings: &[(f64, i32)],
    fill: FillRule,
) {
    let mut winding = 0;
    let mut start = 0.0_f64;
    for &(end, direction) in crossings {
        if winding != 0 && (matches!(fill, FillRule::NonZero) || winding % 2 != 0) {
            for x in crate::canvas::pixel_bound(start.floor()).max(x0)
                ..crate::canvas::pixel_bound(end.ceil()).min(x1)
            {
                let edge = f64::from(x);
                alpha[(x - x0) as usize] += (end.min(edge + 1.0) - start.max(edge)) * 0.25;
            }
        }
        winding += direction;
        start = end;
    }
}

// Integrate horizontal coverage within the visible portion of the icon slot.
pub(super) fn paint(
    target: &mut Target<'_>,
    shape: &[Vec<f64>],
    (x, y): (f64, f64),
    (size, units, color, fill): (f64, f64, super::Color, FillRule),
) {
    paint_rect(target, shape, [x, y, size, size], (units, color, fill));
}

pub(super) fn paint_rect(
    target: &mut Target<'_>,
    shape: &[Vec<f64>],
    [x, y, width, height]: super::Rect,
    (units, color, fill): (f64, super::Color, FillRule),
) {
    let scale = target.scale;
    let (unit_x, unit_y) = (width * scale / units, height * scale / units);
    let left = x * scale;
    let top = y * scale;
    let x0 = crate::canvas::pixel_bound(left.floor()).max(target.clip.left);
    let x1 = crate::canvas::pixel_bound(((x + width) * scale).ceil()).min(target.clip.right);
    let y0 = crate::canvas::pixel_bound(top.floor()).max(target.clip.top);
    let y1 = crate::canvas::pixel_bound(((y + height) * scale).ceil()).min(target.clip.bottom);
    if x0 >= x1 || y0 >= y1 || target.opacity <= 0.0 {
        return;
    }
    let mut alpha = vec![0.0; (x1 - x0) as usize];
    let mut crossings = Vec::with_capacity(16);
    for row in y0..y1 {
        alpha.fill(0.0);
        for sub in 0..4 {
            let y = (f64::from(row) + (f64::from(sub) + 0.5) / 4.0 - top) / unit_y;
            scanline(shape, y, (left, unit_x), &mut crossings);
            cover_scanline(&mut alpha, (x0, x1), &crossings, fill);
        }
        for (x, &coverage) in (x0..x1).zip(&alpha) {
            if coverage > 0.0 {
                target.blend((x, row), color, coverage);
            }
        }
    }
}
