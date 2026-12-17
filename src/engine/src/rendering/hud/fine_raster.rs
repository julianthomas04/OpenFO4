//! A HUD art frame rasterised once at a fine resolution, with what the art shader needs to draw
//! it at any size and sub-pixel place: its coverage, and the coverage of the art swept down and
//! right for its drop shadow.
//!
//! The shader draws a pixel as the average of the fine coverage over the pixel's footprint, the
//! box filter a vector renderer applies at the size it draws at. So one raster serves every size
//! and place, and its edges stay as sharp as anti-aliasing makes them; [`OVERSAMPLE`] texels per
//! pixel at the largest size put an edge within 1/16 px of its place.
//!
//! The shadow is the art swept down and right by the shadow reach, black and opaque in the
//! original, its edges as crisp as the art's, and nothing of it left of or above the art's own
//! extent (beneath the art it shows only through the art's partly covered rim). The
//! swept art is the union of the art shifted over every offset in `0..=reach` texels on both
//! axes, and the most of a box is the most of its rows' most: a sliding maximum along the rows,
//! then along the columns. [`swept`] makes it for one reach, rounded to whole texels, which is
//! at most half a texel (1/8 px at [`OVERSAMPLE`]) from the reach. The art is swept as if it were
//! opaque, from its [`geometric`] coverage, so semi-transparent art casts a full shadow.

use std::collections::VecDeque;

use resvg::{tiny_skia, usvg};

use crate::rendering::svg_raster::{BadRasterSize, check_size};

/// Fine texels per framebuffer pixel at the largest size a frame is drawn at, on each axis. The
/// rasteriser resolves edges to a quarter texel, so an edge lies within 1/16 px of its place.
pub const OVERSAMPLE: f32 = 4.0;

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

/// A frame's fine texels, row by row: the share of each texel the art covers, as bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FineRaster {
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

/// The fine raster of `tree`, whose frame spans `bounds`, framed as `framing` says: the art's
/// coverage of the texels.
pub fn rasterise(
    tree: &usvg::Tree,
    bounds: [f32; 4],
    framing: Framing,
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
    let coverage = pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| rgba[3])
        .collect();
    Ok(FineRaster {
        width,
        height,
        coverage,
    })
}

/// The art's coverage of the texels of a raster [`rasterise`] makes, `factor` times as fine on
/// each axis, so that texel `(x, y)` of the raster is the block of `factor` x `factor` of them
/// from `(factor * x, factor * y)`; the size of the finer raster, and its coverage as shares.
/// Rows and columns it lacks are empty.
#[cfg(test)]
pub fn render_finer(
    tree: &usvg::Tree,
    bounds: [f32; 4],
    framing: Framing,
    factor: u32,
) -> Result<(u32, u32, Vec<f32>), BadRasterSize> {
    let finer = Framing {
        density: framing.density * factor as f32,
        lead: framing.lead * factor,
        trail: framing.trail * factor,
    };
    let raster = rasterise(tree, bounds, finer)?;
    let shares = raster
        .coverage
        .iter()
        .map(|&byte| f32::from(byte) / 255.0)
        .collect();
    Ok((raster.width, raster.height, shares))
}

impl FineRaster {
    fn at(&self, x: i64, y: i64) -> u8 {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
            return 0;
        }
        self.coverage[y as usize * self.width as usize + x as usize]
    }
}

/// The share of each texel of `raster` the art's shapes cover, whatever their opacity: the
/// coverage over the most coverage in the 3 x 3 texels around it, so an anti-aliased edge of
/// opaque art keeps its share and semi-transparent art covers its texels whole.
///
/// The raster holds the coverage times the opacity, so the shapes' own coverage is only estimated
/// from the neighbourhood, and the estimate is wrong in two cases:
/// - A stroke thinner than a texel (under 0.25 px at [`OVERSAMPLE`]) has no texel it covers more
///   than partly, so its texels are taken as covered whole and it casts a shadow thicker than
///   itself.
/// - A semi-transparent shape next to an opaque one is divided by the opaque one's coverage, so
///   it casts only its opacity's share of a shadow.
///
/// The installed art has neither: it has no opacity, and its thinnest stroke is about 0.64 px at
/// 1920 x 1080, 2.6 texels.
pub fn geometric(raster: &FineRaster) -> FineRaster {
    let coverage = (0..i64::from(raster.height))
        .flat_map(|y| (0..i64::from(raster.width)).map(move |x| (x, y)))
        .map(|(x, y)| {
            let own = raster.at(x, y);
            if own == 0 {
                return 0;
            }
            let most = (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| raster.at(x + dx, y + dy)))
                .max()
                .unwrap_or(own);
            (f32::from(own) / f32::from(most) * 255.0).round() as u8
        })
        .collect();
    FineRaster {
        width: raster.width,
        height: raster.height,
        coverage,
    }
}

/// Each value of `line` as the most of itself and the `reach` before it.
fn trailing_max(line: &mut [u8], reach: usize) {
    let source = line.to_vec();
    let mut window: VecDeque<usize> = VecDeque::new();
    for (at, &value) in source.iter().enumerate() {
        while window.back().is_some_and(|&back| source[back] <= value) {
            window.pop_back();
        }
        window.push_back(at);
        while window.front().is_some_and(|&front| front + reach < at) {
            window.pop_front();
        }
        line[at] = source[window[0]];
    }
}

/// The coverage of the art swept down and right by `reach` texels, from its `geometric` coverage:
/// the most of the texels up to `reach` left of a texel in its row and then up to `reach` above
/// it in its column, which is the union of the art shifted over every offset of whole texels in
/// `0..=reach` on both axes.
pub fn swept(geometric: &FineRaster, reach: u32) -> FineRaster {
    let mut swept = geometric.clone();
    let (width, height) = (swept.width as usize, swept.height as usize);
    let reach = reach as usize;
    for row in swept.coverage.chunks_exact_mut(width) {
        trailing_max(row, reach);
    }
    let mut column = vec![0; height];
    for x in 0..width {
        for (y, value) in column.iter_mut().enumerate() {
            *value = swept.coverage[y * width + x];
        }
        trailing_max(&mut column, reach);
        for (y, &value) in column.iter().enumerate() {
            swept.coverage[y * width + x] = value;
        }
    }
    swept
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raster whose rows are `rows`, coverage as shares.
    fn raster(rows: &[&[f32]]) -> FineRaster {
        FineRaster {
            width: rows[0].len() as u32,
            height: rows.len() as u32,
            coverage: rows
                .iter()
                .flat_map(|row| row.iter().map(|&share| (share * 255.0).round() as u8))
                .collect(),
        }
    }

    fn share(raster: &FineRaster, x: u32, y: u32) -> f32 {
        f32::from(raster.coverage[(y * raster.width + x) as usize]) / 255.0
    }

    /// The swept coverage by the definition: the most of the geometric coverage shifted by every
    /// whole-texel offset in `0..=reach` on both axes.
    fn brute_force(raster: &FineRaster, reach: i64) -> Vec<u8> {
        let geometric = geometric(raster);
        (0..i64::from(raster.height))
            .flat_map(|y| (0..i64::from(raster.width)).map(move |x| (x, y)))
            .map(|(x, y)| {
                (0..=reach)
                    .flat_map(|dy| (0..=reach).map(move |dx| (dx, dy)))
                    .map(|(dx, dy)| geometric.at(x - dx, y - dy))
                    .max()
                    .unwrap()
            })
            .collect()
    }

    #[test]
    fn the_sliding_maxima_are_the_union_of_the_shifted_art_for_any_art_and_reach() {
        // A deterministic scatter of texels of every share, some full, most empty.
        let (width, height) = (23, 17);
        let mut state = 12345_u32;
        let coverage = (0..width * height)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                match state >> 28 {
                    0..=10 => 0,
                    11 => 255,
                    other => (other * 17) as u8,
                }
            })
            .collect();
        let raster = FineRaster {
            width,
            height,
            coverage,
        };
        for reach in [0, 1, 2, 5, 11, 40] {
            assert_eq!(
                swept(&geometric(&raster), reach).coverage,
                brute_force(&raster, i64::from(reach)),
                "reach {reach}"
            );
        }
    }

    #[test]
    fn a_vertical_stroke_sweeps_right_to_its_edge_plus_the_reach_whatever_its_place() {
        // Three rows of a stroke whose texels cover 0.5, 1.0 or 0.5 and 1.0: swept 2 texels.
        let starting_between: &[f32] = &[0.0, 0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let ending_between: &[f32] = &[0.0, 1.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        for (line, expected) in [
            (starting_between, [0.0, 0.5, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]),
            (ending_between, [0.0, 1.0, 1.0, 1.0, 0.5, 0.0, 0.0, 0.0]),
        ] {
            let swept = swept(&geometric(&raster(&[line, line, line])), 2);
            for (x, want) in expected.into_iter().enumerate() {
                let got = share(&swept, x as u32, 1);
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
        let swept = swept(&geometric(&raster(&[empty, top, line, line, line])), 3);
        for y in 2..5 {
            assert!(
                (share(&swept, 1, y) - 0.25).abs() < 0.01,
                "left edge row {y}"
            );
        }
        assert!((share(&swept, 2, 1) - 0.4).abs() < 0.01, "top edge");
        assert_eq!(share(&swept, 0, 3), 0.0);
        assert_eq!(share(&swept, 3, 0), 0.0);
    }

    #[test]
    fn semi_transparent_art_sweeps_as_if_it_were_opaque() {
        let empty: &[f32] = &[0.0; 6];
        let line: &[f32] = &[0.0, 0.5, 0.5, 0.0, 0.0, 0.0];
        let swept = swept(
            &geometric(&raster(&[empty, line, line, empty, empty, empty])),
            2,
        );
        for x in 1..=4 {
            assert_eq!(share(&swept, x, 2), 1.0, "{x}");
        }
        assert_eq!(share(&swept, 5, 2), 0.0);
        assert_eq!(share(&swept, 1, 4), 1.0);
        assert_eq!(share(&swept, 1, 5), 0.0);
    }

    #[test]
    fn an_anti_aliased_edge_keeps_its_share_where_the_art_is_swept_from_it() {
        let line: &[f32] = &[0.0, 0.25, 1.0, 1.0, 0.0];
        let swept = swept(&geometric(&raster(&[line; 3])), 0);
        assert!((share(&swept, 1, 1) - 0.25).abs() < 0.01);
    }

    #[test]
    fn the_geometric_coverage_is_estimated_from_the_neighbourhood_with_the_limits_it_documents() {
        let empty: &[f32] = &[0.0; 7];
        // A stroke thinner than a texel, alone: taken as covering its texel whole.
        let hairline: &[f32] = &[0.0, 0.0, 0.2, 0.0, 0.0, 0.0, 0.0];
        // A half-opaque shape touching an opaque one: divided by the opaque one's coverage.
        let touching: &[f32] = &[0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 0.0];
        let geometric = geometric(&raster(&[empty, hairline, empty, empty, touching, empty]));
        assert_eq!(share(&geometric, 2, 1), 1.0);
        assert!((share(&geometric, 4, 4) - 0.5).abs() < 0.01);
        assert_eq!(share(&geometric, 5, 4), 1.0);
    }
}
