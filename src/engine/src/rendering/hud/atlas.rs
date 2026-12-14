//! The HUD art atlas: every frame the HUD widgets draw, rasterised at one framebuffer scale into
//! a single coverage texture (one byte per texel, the art's alpha), packed shelf by shelf.

use resvg::usvg;

use crate::rendering::svg_raster::{self, BadRasterSize};

/// Empty texels around every frame, so the linear filter never reaches a neighbour.
const GUTTER: u32 = 1;
/// The narrowest atlas tried; small enough that a handful of icons does not waste memory.
const MIN_EDGE: u32 = 64;

/// A frame's place in the atlas, in texels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Where every frame lies in an atlas of `size` texels; `slots` follow the order of the sizes
/// they were packed from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packing {
    pub size: (u32, u32),
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AtlasError {
    #[error("the HUD art does not fit an atlas of {max_edge} x {max_edge} texels")]
    Full { max_edge: u32 },
    #[error("a HUD art frame cannot be rasterised: {0}")]
    Raster(#[from] BadRasterSize),
}

/// Packs rectangles of `sizes` texels into the narrowest power-of-two-wide atlas, from
/// [`MIN_EDGE`] up to `max_edge`, whose shelves stay within as many rows as it is wide. Tallest
/// first, left to right, a new shelf when a row is full.
pub fn pack(sizes: &[(u32, u32)], max_edge: u32) -> Result<Packing, AtlasError> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(sizes[index].1));
    let mut width = MIN_EDGE.min(max_edge);
    loop {
        if let Some(packing) = pack_into(sizes, &order, width) {
            return Ok(packing);
        }
        if width >= max_edge {
            return Err(AtlasError::Full { max_edge });
        }
        width = (width * 2).min(max_edge);
    }
}

/// The shelves of `sizes`, taken in `order`, in an atlas `width` texels wide; `None` when a
/// rectangle is wider than the atlas or the shelves grow taller than it is wide.
fn pack_into(sizes: &[(u32, u32)], order: &[usize], width: u32) -> Option<Packing> {
    let mut slots = vec![
        Slot {
            x: 0,
            y: 0,
            w: 0,
            h: 0
        };
        sizes.len()
    ];
    let (mut x, mut y, mut shelf_height) = (GUTTER, GUTTER, 0);
    for &index in order {
        let (w, h) = sizes[index];
        if GUTTER + w + GUTTER > width {
            return None;
        }
        if x + w + GUTTER > width {
            y += shelf_height + GUTTER;
            x = GUTTER;
            shelf_height = 0;
        }
        slots[index] = Slot { x, y, w, h };
        x += w + GUTTER;
        shelf_height = shelf_height.max(h);
    }
    let height = y + shelf_height + GUTTER;
    (height <= width).then_some(Packing {
        size: (width, height),
        slots,
    })
}

/// How far a scaled size may lie from a whole number of texels and still be that number. The
/// bounds pass through a few `f32` multiplications and subtractions (the compass marker scale,
/// the framebuffer scale), whose rounding error is about 1e-7 of the size, so a few thousandths
/// of a texel at the largest atlas edge and far less at icon sizes; a thousandth of a texel is
/// above that and below anything an authored size means.
const WHOLE_TEXEL_TOLERANCE: f32 = 1e-3;

/// The texels a frame of symbol-local `bounds` (stage pixels) covers at `scale` framebuffer
/// pixels per stage pixel: its stage size scaled, rounded up to whole texels, except that a size
/// within [`WHOLE_TEXEL_TOLERANCE`] of a whole number is that number.
pub fn raster_size(bounds: [f32; 4], scale: f32) -> (u32, u32) {
    let [x_min, y_min, x_max, y_max] = bounds;
    (
        whole_texels((x_max - x_min) * scale),
        whole_texels((y_max - y_min) * scale),
    )
}

fn whole_texels(size: f32) -> u32 {
    let nearest = size.round();
    if (size - nearest).abs() <= WHOLE_TEXEL_TOLERANCE {
        nearest as u32
    } else {
        size.ceil() as u32
    }
}

/// One frame to rasterise: its parsed SVG and the clip's symbol-local bounds.
pub struct AtlasFrame<'a> {
    pub tree: &'a usvg::Tree,
    pub bounds: [f32; 4],
}

/// The frames rasterised at one scale: the coverage texels, row by row, and where each frame is.
#[derive(Debug)]
pub struct Atlas {
    pub scale: f32,
    pub packing: Packing,
    pub coverage: Vec<u8>,
}

impl Atlas {
    /// Rasterises every frame at `scale`, each stretched over its [`raster_size`], and packs
    /// them; the slots follow the order of `frames`.
    pub fn rasterise(
        frames: &[AtlasFrame<'_>],
        scale: f32,
        max_edge: u32,
    ) -> Result<Self, AtlasError> {
        let sizes: Vec<(u32, u32)> = frames
            .iter()
            .map(|frame| raster_size(frame.bounds, scale))
            .collect();
        let packing = pack(&sizes, max_edge)?;
        let (width, height) = packing.size;
        let mut coverage = vec![0; width as usize * height as usize];
        for (frame, slot) in frames.iter().zip(&packing.slots) {
            let pixmap = svg_raster::render(frame.tree, slot.w, slot.h)?;
            for (row, texels) in pixmap.data().chunks_exact(slot.w as usize * 4).enumerate() {
                let start = (slot.y as usize + row) * width as usize + slot.x as usize;
                let alphas = texels.as_chunks::<4>().0.iter().map(|rgba| rgba[3]);
                for (target, alpha) in coverage[start..start + slot.w as usize]
                    .iter_mut()
                    .zip(alphas)
                {
                    *target = alpha;
                }
            }
        }
        Ok(Self {
            scale,
            packing,
            coverage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlap(a: Slot, b: Slot) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    fn assert_valid(packing: &Packing, sizes: &[(u32, u32)]) {
        assert_eq!(packing.slots.len(), sizes.len());
        for (slot, &(w, h)) in packing.slots.iter().zip(sizes) {
            assert_eq!((slot.w, slot.h), (w, h));
            assert!(slot.x >= GUTTER && slot.y >= GUTTER, "{slot:?}");
            assert!(slot.x + slot.w + GUTTER <= packing.size.0, "{slot:?}");
            assert!(slot.y + slot.h + GUTTER <= packing.size.1, "{slot:?}");
        }
        for (i, a) in packing.slots.iter().enumerate() {
            for b in &packing.slots[i + 1..] {
                let grown = Slot {
                    x: a.x - GUTTER,
                    y: a.y - GUTTER,
                    w: a.w + 2 * GUTTER,
                    h: a.h + 2 * GUTTER,
                };
                assert!(!overlap(grown, *b), "{a:?} and {b:?} touch");
            }
        }
    }

    #[test]
    fn packed_frames_keep_their_sizes_and_a_gutter_apart_inside_the_atlas() {
        let sizes: Vec<(u32, u32)> = (0..90).map(|i| (10 + i % 23, 8 + i % 17)).collect();
        let packing = pack(&sizes, 4096).unwrap();
        assert_valid(&packing, &sizes);
        assert!(packing.size.0.is_power_of_two());
        assert!(packing.size.1 <= packing.size.0);
    }

    #[test]
    fn a_few_small_frames_fit_the_narrowest_atlas() {
        let sizes = [(20, 20), (21, 21)];
        let packing = pack(&sizes, 4096).unwrap();
        assert_eq!(packing.size.0, MIN_EDGE);
        assert_valid(&packing, &sizes);
    }

    #[test]
    fn the_atlas_grows_wider_when_the_frames_overflow_it() {
        let sizes = vec![(30, 30); 17];
        let packing = pack(&sizes, 4096).unwrap();
        assert_eq!(packing.size.0, 256);
        assert_valid(&packing, &sizes);
    }

    #[test]
    fn frames_that_overflow_the_largest_atlas_are_refused() {
        assert_eq!(
            pack(&[(30, 30); 17], 128),
            Err(AtlasError::Full { max_edge: 128 })
        );
        assert_eq!(
            pack(&[(128, 4)], 128),
            Err(AtlasError::Full { max_edge: 128 })
        );
    }

    #[test]
    fn no_frames_pack_into_an_empty_atlas_of_nonzero_size() {
        let packing = pack(&[], 4096).unwrap();
        assert_eq!(packing.slots, []);
        assert!(packing.size.0 > 0 && packing.size.1 > 0);
    }

    #[test]
    fn a_frame_takes_whole_texels_of_its_scaled_stage_size() {
        assert_eq!(raster_size([-10.6, -10.85, 10.6, 10.35], 1.0), (22, 22));
        assert_eq!(raster_size([-10.0, -5.0, 10.0, 5.0], 1.5), (30, 15));
    }

    #[test]
    fn a_size_that_is_whole_up_to_float_noise_stays_that_number() {
        let noisy = 27.000_004_f32;
        assert_ne!(noisy, 27.0);
        assert_eq!(raster_size([0.0, 0.0, noisy, noisy], 1.0), (27, 27));
        assert_eq!(
            raster_size([0.0, 0.0, 26.999_996, 26.999_996], 1.0),
            (27, 27)
        );
        assert_eq!(raster_size([0.0, 0.0, 27.002, 27.002], 1.0), (28, 28));
    }

    const HALF_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4" viewBox="-4 -2 8 4"><rect x="-4" y="-2" width="4" height="4" fill="white"/></svg>"#;

    #[test]
    fn the_coverage_of_each_frame_lands_in_its_slot() {
        let tree = usvg::Tree::from_data(HALF_SVG.as_bytes(), &usvg::Options::default()).unwrap();
        let frame = AtlasFrame {
            tree: &tree,
            bounds: [-4.0, -2.0, 4.0, 2.0],
        };
        let atlas = Atlas::rasterise(&[frame], 2.0, 4096).unwrap();
        let slot = atlas.packing.slots[0];
        assert_eq!((slot.w, slot.h), (16, 8));
        let at = |x: u32, y: u32| atlas.coverage[(y * atlas.packing.size.0 + x) as usize];
        assert_eq!(at(slot.x + 3, slot.y + 4), 255);
        assert_eq!(at(slot.x + 12, slot.y + 4), 0);
        assert_eq!(at(slot.x - 1, slot.y + 4), 0);
        let covered: usize = atlas
            .coverage
            .iter()
            .map(|&alpha| usize::from(alpha == 255))
            .sum();
        assert_eq!(covered, 8 * 8);
    }
}
