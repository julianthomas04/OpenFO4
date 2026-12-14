//! A HUD art frame rasterised once at a fine resolution, with what the art shader needs to draw
//! it at any size and sub-pixel place: its coverage, and the fields its drop shadow is drawn from.
//!
//! The shader draws a pixel as the average of the fine coverage over the pixel's footprint, the
//! box filter a vector renderer applies at the size it draws at. So one raster serves every size
//! and place, and its edges stay as sharp as anti-aliasing makes them; [`OVERSAMPLE`] texels per
//! pixel at the largest size put an edge within 1/32 px of its place.
//!
//! The shadow is the art swept down and right by the shadow reach, black and opaque in the
//! original, its edges as crisp as the art's, and nothing of it left of or above the art. Its
//! coverage of a fine texel does not depend on the drawn size but through the reach in texels, so
//! each texel stores the distances (up and left, the larger of the two offsets) to the art that
//! could sweep over it, and the shader ramps them against the reach of the size it draws at.
//! The shadow is not drawn as the most of the art's coverage over shifted copies, though that
//! needs no fields: a pixel's coverage of a stroke narrower than the pixel never reaches 1, so the
//! 0.5 px strokes of the marker art (0.64 px at 1080p) would cast a shadow 64 % black at best; the
//! coverage of copies shifted right or down by a little on a half-covered left edge pixel leaves
//! 12.5 % to 25 % of that pixel's world darkened; and copies a quarter pixel apart over the reach
//! of 2.667 px take 3000 to 6000 texel reads a pixel.

use resvg::{tiny_skia, usvg};

use crate::rendering::svg_raster::{BadRasterSize, check_size};

/// Fine texels per framebuffer pixel at the largest size a frame is drawn at, on each axis. The
/// rasteriser resolves edges to a quarter texel, so an edge lies within 1/16 px of its place.
pub const OVERSAMPLE: f32 = 4.0;

/// Fixed-point steps per fine texel of a stored shadow distance.
pub const DISTANCE_STEPS_PER_TEXEL: f32 = 64.0;
/// Added to a distance before it is stored, so the stored value is never negative.
pub const DISTANCE_BIAS: f32 = 1.0;
/// The stored distance of a texel no art reaches; beyond every reach the shader ramps.
const NO_SOURCE: u16 = u16::MAX;

/// Coverage at or above this is full: the byte of full coverage, read back as a share.
const FULL: f32 = 1.0 - 0.5 / 255.0;

/// How a frame's bounds lie in its fine raster.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Framing {
    /// Fine texels per symbol-local pixel.
    pub density: f32,
    /// Empty texels left of and above the bounds.
    pub lead: u32,
    /// Texels right of and below the bounds, which the shadow reaches into.
    pub trail: u32,
}

impl Framing {
    /// The raster size of `bounds`.
    pub fn size(&self, bounds: [f32; 4]) -> (u32, u32) {
        let [x_min, y_min, x_max, y_max] = bounds;
        let span = |extent: f32| {
            let inside = (extent * self.density).ceil() as u32;
            self.lead.saturating_add(inside).saturating_add(self.trail)
        };
        (span(x_max - x_min), span(y_max - y_min))
    }
}

/// A frame's fine texels, row by row.
#[derive(Debug)]
pub struct FineRaster {
    pub width: u32,
    pub height: u32,
    /// Per texel: the art's coverage; its geometric coverage, which semi-transparent art covers
    /// whole; the height of the art of the nearest texel left in the row; the width of the art of
    /// the nearest texel above in the column. Bytes of a share.
    pub coverage: Vec<[u8; 4]>,
    /// Per texel: the shadow distances, in [`DISTANCE_STEPS_PER_TEXEL`] steps after
    /// [`DISTANCE_BIAS`], to the art up and left of it, to the art left in its row and to the art
    /// above in its column; the fourth is unused.
    pub distances: Vec<[u16; 4]>,
}

/// The fine raster of `tree`, whose frame spans `bounds`, framed as `framing` says, with shadow
/// distances out to `reach` texels.
pub fn rasterise(
    tree: &usvg::Tree,
    bounds: [f32; 4],
    framing: Framing,
    reach: u32,
) -> Result<FineRaster, BadRasterSize> {
    let (width, height) = framing.size(bounds);
    check_size(width, height)?;
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or(BadRasterSize { width, height })?;
    let [x_min, y_min, x_max, y_max] = bounds;
    let lead = framing.lead as f32;
    let transform = tiny_skia::Transform::from_row(
        (x_max - x_min) * framing.density / tree.size().width(),
        0.0,
        0.0,
        (y_max - y_min) * framing.density / tree.size().height(),
        lead,
        lead,
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let coverage: Vec<f32> = pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| f32::from(rgba[3]) / 255.0)
        .collect();
    Ok(Fields::new(width, height, coverage).finish(reach))
}

/// The part of a texel the art covers, as a rectangle of the texel's area: its right and bottom
/// edges and its width and height, in texels from the texel's corner.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Region {
    right: f32,
    bottom: f32,
    width: f32,
    height: f32,
}

/// Where on one axis the art of a texel ends that spans `extent` of it, with its neighbours
/// before and after it on that axis empty as `before` and `after` say: against the covered
/// neighbour, centred between two empty ones.
fn place(before: bool, after: bool, extent: f32) -> f32 {
    match (before, after) {
        (false, true) => extent,
        (true, true) => 0.5 + extent / 2.0,
        (_, false) => 1.0,
    }
}

/// The working state of the fields of one raster.
struct Fields {
    width: u32,
    height: u32,
    coverage: Vec<f32>,
    geometric: Vec<f32>,
}

impl Fields {
    fn new(width: u32, height: u32, coverage: Vec<f32>) -> Self {
        let mut fields = Self {
            width,
            height,
            geometric: vec![0.0; coverage.len()],
            coverage,
        };
        fields.geometric = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| fields.geometric_at(x, y))
            .collect();
        fields
    }

    fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    /// The coverage at `(x, y)` displaced by `(dx, dy)`, none outside the raster.
    fn around(&self, values: &[f32], x: u32, y: u32, dx: i32, dy: i32) -> f32 {
        let (Some(x), Some(y)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
            return 0.0;
        };
        if x >= self.width || y >= self.height {
            return 0.0;
        }
        values[self.index(x, y)]
    }

    /// The share of the texel the art's shapes cover, whatever their opacity: the coverage over
    /// the most coverage around it, so an anti-aliased edge of opaque art keeps its share and
    /// semi-transparent art covers its texels whole.
    fn geometric_at(&self, x: u32, y: u32) -> f32 {
        let own = self.coverage[self.index(x, y)];
        if own <= 0.0 {
            return 0.0;
        }
        let most = (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| self.around(&self.coverage, x, y, dx, dy))
            .fold(own, f32::max);
        (own / most).min(1.0)
    }

    /// The rectangle the art covers in the texel `(x, y)`, of its geometric coverage and against
    /// whichever neighbours the art covers. Next to an empty neighbour on one axis only, the
    /// share is the extent on that axis. At a corner the art of the covered neighbour in the row
    /// spans the corner's height (an edge along the row), else the one in the column its width;
    /// a texel with neither takes the square root of its share on both axes.
    fn region(&self, x: u32, y: u32) -> Region {
        let share = self.geometric[self.index(x, y)];
        let near = |dx, dy| self.around(&self.geometric, x, y, dx, dy);
        let (left, right, up, down) = (near(-1, 0), near(1, 0), near(0, -1), near(0, 1));
        let [left_empty, right_empty, up_empty, down_empty] =
            [left, right, up, down].map(|value| value <= 0.0);
        let along = |before_empty: bool, after_empty: bool, before: f32, after: f32| {
            match (before_empty, after_empty) {
                (true, false) => Some(after),
                (false, true) => Some(before),
                _ => None,
            }
            .filter(|&extent| extent >= share)
        };
        let (width, height) = match (left_empty || right_empty, up_empty || down_empty) {
            (true, false) => (share, 1.0),
            (false, true) => (1.0, share),
            (true, true) => {
                if let Some(height) = along(left_empty, right_empty, left, right) {
                    (share / height, height)
                } else if let Some(width) = along(up_empty, down_empty, up, down) {
                    (width, share / width)
                } else {
                    (share.sqrt(), share.sqrt())
                }
            }
            (false, false) => (1.0, 1.0),
        };
        Region {
            right: place(left_empty, right_empty, width),
            bottom: place(up_empty, down_empty, height),
            width,
            height,
        }
    }

    /// Whether the art of `(x, y)` sweeps over nothing that the art right of and below it does
    /// not sweep over too: both are covered whole.
    fn hidden(&self, x: u32, y: u32) -> bool {
        self.around(&self.geometric, x, y, 1, 0) >= FULL
            && self.around(&self.geometric, x, y, 0, 1) >= FULL
    }

    /// The finished raster with the shadow distances out to `reach` texels.
    fn finish(self, reach: u32) -> FineRaster {
        let count = self.coverage.len();
        let mut diagonal = vec![f32::INFINITY; count];
        let mut row = vec![(f32::INFINITY, 0.0_f32); count];
        let mut column = vec![(f32::INFINITY, 0.0_f32); count];
        let nearer = |held: &mut (f32, f32), distance: f32, extent: f32| {
            if distance < held.0 || (distance <= held.0 && extent > held.1) {
                *held = (distance, extent);
            }
        };
        for y in 0..self.height {
            for x in 0..self.width {
                if self.geometric[self.index(x, y)] <= 0.0 || self.hidden(x, y) {
                    continue;
                }
                let region = self.region(x, y);
                let (art_right, art_bottom) = (x as f32 + region.right, y as f32 + region.bottom);
                let x_end = (x + reach).min(self.width - 1);
                let y_end = (y + reach).min(self.height - 1);
                for tx in x + 1..=x_end {
                    let at = self.index(tx, y);
                    nearer(&mut row[at], tx as f32 + 0.5 - art_right, region.height);
                }
                for ty in y + 1..=y_end {
                    let at = self.index(x, ty);
                    nearer(&mut column[at], ty as f32 + 0.5 - art_bottom, region.width);
                    for tx in x + 1..=x_end {
                        let at = self.index(tx, ty);
                        let distance =
                            (tx as f32 + 0.5 - art_right).max(ty as f32 + 0.5 - art_bottom);
                        diagonal[at] = diagonal[at].min(distance);
                    }
                }
            }
        }
        let byte = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
        let coverage = (0..count)
            .map(|at| {
                [
                    byte(self.coverage[at]),
                    byte(self.geometric[at]),
                    byte(row[at].1),
                    byte(column[at].1),
                ]
            })
            .collect();
        let distances = (0..count)
            .map(|at| {
                [
                    stored(diagonal[at]),
                    stored(row[at].0),
                    stored(column[at].0),
                    NO_SOURCE,
                ]
            })
            .collect();
        FineRaster {
            width: self.width,
            height: self.height,
            coverage,
            distances,
        }
    }
}

/// A distance in texels as stored: fixed point after the bias, [`NO_SOURCE`] when nothing is in
/// reach.
fn stored(distance: f32) -> u16 {
    let steps = ((distance + DISTANCE_BIAS) * DISTANCE_STEPS_PER_TEXEL).round();
    if steps.is_finite() {
        steps.clamp(0.0, f32::from(NO_SOURCE)) as u16
    } else {
        NO_SOURCE
    }
}

/// A stored distance back in texels.
#[cfg(test)]
pub fn distance(stored: u16) -> f32 {
    f32::from(stored) / DISTANCE_STEPS_PER_TEXEL - DISTANCE_BIAS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields of a raster whose rows are `rows`, coverage as shares.
    fn fields(rows: &[&[f32]], reach: u32) -> FineRaster {
        let width = rows[0].len() as u32;
        let coverage = rows.iter().flat_map(|row| row.iter().copied()).collect();
        Fields::new(width, rows.len() as u32, coverage).finish(reach)
    }

    fn at(raster: &FineRaster, x: u32, y: u32) -> ([u8; 4], [f32; 3]) {
        let index = (y * raster.width + x) as usize;
        let [diagonal, row, column, _] = raster.distances[index];
        (
            raster.coverage[index],
            [distance(diagonal), distance(row), distance(column)],
        )
    }

    /// The swept coverage the shader takes of a texel at `reach` texels.
    fn swept(raster: &FineRaster, x: u32, y: u32, reach: f32) -> f32 {
        let ([_, geometric, height, width], [diagonal, row, column]) = at(raster, x, y);
        let ramp = |distance: f32| (0.5 + reach - distance).clamp(0.0, 1.0);
        let share = |byte: u8| f32::from(byte) / 255.0;
        share(geometric)
            .max(ramp(diagonal))
            .max(share(height) * ramp(row))
            .max(share(width) * ramp(column))
    }

    #[test]
    fn a_vertical_stroke_sweeps_right_to_its_edge_plus_the_reach_whatever_its_place() {
        let reach = 2.25;
        // Three rows of a 1.5 texel stroke, starting half into texel 1 and ending at 3.0, or
        // starting at 1.0 and ending half into texel 2: swept to 5.25 and to 4.75.
        let starting_between: &[f32] = &[0.0, 0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let ending_between: &[f32] = &[0.0, 1.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        for (line, expected) in [
            (starting_between, [0.0, 0.5, 1.0, 1.0, 1.0, 0.25, 0.0, 0.0]),
            (ending_between, [0.0, 1.0, 1.0, 1.0, 0.75, 0.0, 0.0, 0.0]),
        ] {
            let raster = fields(&[line, line, line], 8);
            for (x, want) in expected.into_iter().enumerate() {
                let got = swept(&raster, x as u32, 1, reach);
                assert!(
                    (got - want).abs() < 0.01,
                    "{line:?} texel {x}: {got} vs {want}"
                );
            }
        }
    }

    #[test]
    fn the_left_and_top_edges_sweep_over_nothing_beyond_the_art() {
        let empty: &[f32] = &[0.0; 5];
        let line: &[f32] = &[0.0, 0.25, 1.0, 1.0, 0.0];
        let top: &[f32] = &[0.0, 0.1, 0.4, 0.4, 0.0];
        let raster = fields(&[empty, top, line, line, line], 8);
        for y in 2..5 {
            let got = swept(&raster, 1, y, 3.0);
            assert!((got - 0.25).abs() < 0.01, "left edge row {y}: {got}");
        }
        let got = swept(&raster, 2, 1, 3.0);
        assert!((got - 0.4).abs() < 0.01, "top edge: {got}");
        assert_eq!(swept(&raster, 0, 3, 3.0), 0.0);
        assert_eq!(swept(&raster, 3, 0, 3.0), 0.0);
    }

    #[test]
    fn semi_transparent_art_sweeps_as_if_it_were_opaque() {
        let empty: &[f32] = &[0.0; 6];
        let line: &[f32] = &[0.0, 0.5, 0.5, 0.0, 0.0, 0.0];
        let raster = fields(&[empty, line, line, empty, empty, empty], 8);
        let ([coverage, geometric, ..], _) = at(&raster, 1, 1);
        assert_eq!((coverage, geometric), (128, 255));
        for x in 1..=4 {
            assert_eq!(swept(&raster, x, 2, 2.0), 1.0, "{x}");
        }
        assert_eq!(swept(&raster, 5, 2, 2.0), 0.0);
    }

    #[test]
    fn distances_beyond_the_reach_are_not_stored() {
        let line: &[f32] = &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let raster = fields(&[line], 3);
        let [_, row, ..] = raster.distances[3];
        assert_eq!(distance(row), 2.5);
        assert_eq!(raster.distances[4][1], NO_SOURCE);
    }
}
