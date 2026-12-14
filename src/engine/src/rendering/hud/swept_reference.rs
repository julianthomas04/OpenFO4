//! The references the shadow's swept raster is tested against: the art drawn as a union of
//! copies of itself, shifted over a square of offsets in steps finer than a fine texel and taking
//! the most coverage, then averaged over the texels or pixels it is compared at. The art is the
//! fine coverage itself, which tests the sweep, or the art drawn finer, which tests what the
//! rasteriser makes of it.

use std::collections::VecDeque;

use resvg::usvg;

use super::fine_raster::{FineRaster, Framing, geometric, render_finer};
use crate::rendering::svg_raster::BadRasterSize;

/// The most of the `steps + 1` cells ending at each cell of `line`.
fn trailing_max(line: &[f32], steps: usize) -> Vec<f32> {
    let mut window: VecDeque<usize> = VecDeque::new();
    line.iter()
        .enumerate()
        .map(|(at, &value)| {
            while window.back().is_some_and(|&back| line[back] <= value) {
                window.pop_back();
            }
            window.push_back(at);
            while window.front().is_some_and(|&front| front + steps < at) {
                window.pop_front();
            }
            line[window[0]]
        })
        .collect()
}

/// `coverage` (rows of `width`) swept right and down: each cell the most coverage of the cells
/// up to `steps` left of it and up to `steps` above it, which is the union of the art shifted
/// by every offset of whole cells in `0..=steps` on both axes.
pub fn swept(coverage: &[f32], width: usize, height: usize, steps: usize) -> Vec<f32> {
    let mut out: Vec<f32> = coverage
        .chunks_exact(width)
        .flat_map(|row| trailing_max(row, steps))
        .collect();
    for x in 0..width {
        let column: Vec<f32> = (0..height).map(|y| out[y * width + x]).collect();
        for (y, value) in trailing_max(&column, steps).into_iter().enumerate() {
            out[y * width + x] = value;
        }
    }
    out
}

/// The mean of each `block` x `block` square of `values` (rows of `width`, `height` rows), as
/// `out_width` x `out_height` squares; cells beyond the values are empty.
pub fn block_means(
    values: &[f32],
    (width, height): (usize, usize),
    block: usize,
    (out_width, out_height): (usize, usize),
) -> Vec<f32> {
    let cell = |x: usize, y: usize| {
        if x < width && y < height {
            values[y * width + x]
        } else {
            0.0
        }
    };
    (0..out_height)
        .flat_map(|by| (0..out_width).map(move |bx| (bx, by)))
        .map(|(bx, by)| {
            let sum: f32 = (0..block)
                .flat_map(|dy| (0..block).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| cell(bx * block + dx, by * block + dy))
                .sum();
            sum / (block * block) as f32
        })
        .collect()
}

/// Cells of the reference per fine texel on each axis when the art is the fine coverage, which
/// it replicates: a whole number of them in the reach of every layout the shadow is tested at
/// (6.667, 8 and 10.667 texels), and more than four steps of shift per texel.
pub const REPLICATION: u32 = 12;

/// Cells per fine texel on each axis of the art drawn finer than the fine raster, as an
/// independent reference of what the rasteriser makes of it.
pub const ART_SUBTEXELS: u32 = 4;

/// The union of the art of `raster` shifted by every offset in `0..=sweep` texels (a whole
/// number of cells) on both axes, per texel: the art as its geometric coverage (see
/// [`geometric`]) replicated into [`REPLICATION`] x [`REPLICATION`] cells a texel.
pub fn union_of_fine_coverage(raster: &FineRaster, sweep: f32) -> Vec<f32> {
    let replicate = REPLICATION as usize;
    let (width, height) = (raster.width as usize, raster.height as usize);
    let art = geometric(raster);
    let cells: Vec<f32> = (0..height * replicate)
        .flat_map(|y| (0..width * replicate).map(move |x| (x, y)))
        .map(|(x, y)| f32::from(art.coverage[y / replicate * width + x / replicate]) / 255.0)
        .collect();
    let steps = sweep * REPLICATION as f32;
    assert!(
        (steps - steps.round()).abs() < 1e-3,
        "{sweep} texels are not a whole number of cells"
    );
    let union = swept(
        &cells,
        width * replicate,
        height * replicate,
        steps.round() as usize,
    );
    block_means(
        &union,
        (width * replicate, height * replicate),
        replicate,
        (width, height),
    )
}

/// The union of `tree`'s art shifted by every offset in `0..=sweep` texels (a whole number of
/// [`ART_SUBTEXELS`]) on both axes, per texel of the raster `framing` makes of it, from the art
/// drawn [`ART_SUBTEXELS`] times as fine.
pub fn union_of_art(
    tree: &usvg::Tree,
    bounds: [f32; 4],
    framing: Framing,
    sweep: f32,
) -> Result<Vec<f32>, BadRasterSize> {
    let (width, height) = framing.size(bounds);
    let (fine_width, fine_height, fine) = render_finer(tree, bounds, framing, ART_SUBTEXELS)?;
    let steps = sweep * ART_SUBTEXELS as f32;
    assert!(
        (steps - steps.round()).abs() < 1e-3,
        "{sweep} texels are not a whole number of subtexels"
    );
    let union = swept(
        &fine,
        fine_width as usize,
        fine_height as usize,
        steps.round() as usize,
    );
    Ok(block_means(
        &union,
        (fine_width as usize, fine_height as usize),
        ART_SUBTEXELS as usize,
        (width as usize, height as usize),
    ))
}

/// `values` (a raster of `width` x `height` texels) averaged over the pixels of `per_px` texels
/// a side that start `lead` texels in, as `(columns, rows, means)`.
pub fn pixel_means(
    values: &[f32],
    (width, height): (usize, usize),
    lead: usize,
    per_px: usize,
) -> (usize, usize, Vec<f32>) {
    let (columns, rows) = ((width - lead) / per_px, (height - lead) / per_px);
    let shifted: Vec<f32> = (lead..height)
        .flat_map(|y| (lead..width).map(move |x| (x, y)))
        .map(|(x, y)| values[y * width + x])
        .collect();
    let means = block_means(
        &shifted,
        (width - lead, height - lead),
        per_px,
        (columns, rows),
    );
    (columns, rows, means)
}

/// The largest absolute difference of `a` and `b`, and how many differ by more than `limit`.
pub fn differences(a: &[f32], b: &[f32], limit: f32) -> (f32, usize) {
    let each = a.iter().zip(b).map(|(a, b)| (a - b).abs());
    (
        each.clone().fold(0.0, f32::max),
        each.filter(|&difference| difference > limit).count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailing_max_holds_each_peak_for_the_steps_after_it() {
        let line = [0.0, 3.0, 1.0, 0.0, 0.0, 2.0, 0.0];
        assert_eq!(trailing_max(&line, 2), [0.0, 3.0, 3.0, 3.0, 1.0, 2.0, 2.0]);
        assert_eq!(trailing_max(&line, 0), line);
    }

    #[test]
    fn a_dot_sweeps_to_a_square_of_the_steps() {
        let mut coverage = vec![0.0; 7 * 7];
        coverage[7 + 1] = 1.0;
        let out = swept(&coverage, 7, 7, 2);
        for y in 0..7 {
            for x in 0..7 {
                let inside = (1..=3).contains(&x) && (1..=3).contains(&y);
                assert_eq!(out[y * 7 + x], if inside { 1.0 } else { 0.0 }, "{x},{y}");
            }
        }
    }

    #[test]
    fn the_sliding_maxima_are_the_most_of_every_shifted_copy() {
        let (width, height) = (9, 8);
        let values: Vec<f32> = (0..width * height)
            .map(|at| ((at * 37 + 11) % 10) as f32 / 10.0)
            .collect();
        for steps in [0, 1, 3, 20] {
            let by_shifts: Vec<f32> = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .map(|(x, y)| {
                    (0..=steps)
                        .flat_map(|dy| (0..=steps).map(move |dx| (dx, dy)))
                        .filter(|&(dx, dy)| dx <= x && dy <= y)
                        .map(|(dx, dy)| values[(y - dy) * width + x - dx])
                        .fold(0.0, f32::max)
                })
                .collect();
            assert_eq!(swept(&values, width, height, steps), by_shifts, "{steps}");
        }
    }

    #[test]
    fn block_means_average_their_cells_and_count_cells_beyond_the_values_as_empty() {
        let values = [1.0, 1.0, 0.0, 0.0, 1.0, 0.0];
        let means = block_means(&values, (3, 2), 2, (2, 1));
        assert_eq!(means, [0.75, 0.0]);
    }
}
