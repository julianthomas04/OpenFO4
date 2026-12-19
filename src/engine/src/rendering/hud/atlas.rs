//! The HUD art atlas: the fine rasters ([`super::fine_raster`]) of the frames drawn so far,
//! and the swept ones of their drop shadows ([`super::fine_raster::swept`]), packed shelf by shelf
//! into one texture of coverage bytes. Rasters are only added: a frame is rasterised the first
//! time it is drawn and kept until the atlas is [cleared](Atlas::clear) for lack of room, which
//! the owner does between two draws, never in the middle of one.

use super::fine_raster::FineRaster;
use crate::rendering::svg_raster::{BadRasterSize, MAX_RASTER_EDGE};

/// The narrowest atlas.
const MIN_EDGE: u32 = 64;
/// How much more area than the rasters' own an atlas is made wide enough for: shelves of
/// rasters of different heights leave gaps.
const PACKING_ROOM: f64 = 1.5;

/// A raster's place in the atlas, in texels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AtlasError {
    #[error("the HUD art does not fit an atlas of {width} x {max_edge} texels")]
    Full { width: u32, max_edge: u32 },
    #[error("a HUD art frame cannot be rasterised: {0}")]
    Raster(#[from] BadRasterSize),
}

/// The texels of the rasters and where each one lies.
#[derive(Debug)]
pub struct Atlas {
    /// Tells this atlas from the ones before it, so a GPU copy of another one is replaced.
    id: u64,
    width: u32,
    height: u32,
    texels: Vec<u8>,
    /// The rasters in the order they were added.
    slots: Vec<Slot>,
    /// Where the next raster goes: the left of the free part of the open shelf, its top and its
    /// height so far.
    shelf: (u32, u32, u32),
}

impl Atlas {
    /// An empty atlas `id` for rasters of up to `widest` x `tallest` texels and `area` texels
    /// together: two of the widest side by side, and wide enough that all of them fit within
    /// [`MAX_RASTER_EDGE`] rows with [`PACKING_ROOM`] for the gaps shelves leave; as tall as the
    /// tallest raster. Both to the next power of two.
    pub fn new(id: u64, widest: u32, tallest: u32, area: u64) -> Self {
        let edge = |texels: u64| {
            let texels = u32::try_from(texels).unwrap_or(u32::MAX);
            texels
                .checked_next_power_of_two()
                .unwrap_or(MAX_RASTER_EDGE)
                .clamp(MIN_EDGE, MAX_RASTER_EDGE)
        };
        let room = (area as f64 * PACKING_ROOM / f64::from(MAX_RASTER_EDGE)).ceil() as u64;
        let width = edge(u64::from(widest).saturating_mul(2).max(room));
        let height = edge(u64::from(tallest));
        let texels = width as usize * height as usize;
        Self {
            id,
            width,
            height,
            texels: vec![0; texels],
            slots: Vec::new(),
            shelf: (0, 0, 0),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The coverage texels, row by row.
    pub fn texels(&self) -> &[u8] {
        &self.texels
    }

    /// The raster in `slot`, copied out.
    pub fn raster(&self, slot: Slot) -> FineRaster {
        let coverage = (slot.y..slot.y + slot.h)
            .flat_map(|y| {
                let start = y as usize * self.width as usize + slot.x as usize;
                self.texels[start..start + slot.w as usize].iter().copied()
            })
            .collect();
        FineRaster {
            width: slot.w,
            height: slot.h,
            coverage,
        }
    }

    /// Whether the rasters fill more than half of the most rows an atlas can have, so that what
    /// one draw adds still fits after it.
    pub fn is_crowded(&self) -> bool {
        let (_, top, height) = self.shelf;
        top + height > MAX_RASTER_EDGE / 2
    }

    /// Forgets every raster and becomes the atlas `id`, of the size it has grown to.
    pub fn clear(&mut self, id: u64) {
        self.id = id;
        self.texels.fill(0);
        self.slots.clear();
        self.shelf = (0, 0, 0);
    }

    /// The rasters in the order they were added.
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    /// Puts `raster` into the next free place, doubling the rows while it does not fit, up to
    /// [`MAX_RASTER_EDGE`]; the rasters already in it keep their place.
    pub fn insert(&mut self, raster: &FineRaster) -> Result<Slot, AtlasError> {
        let (w, h) = (raster.width, raster.height);
        let full = AtlasError::Full {
            width: self.width,
            max_edge: MAX_RASTER_EDGE,
        };
        if w > self.width {
            return Err(full);
        }
        let (mut x, mut y, mut shelf_height) = self.shelf;
        if x + w > self.width {
            y += shelf_height;
            x = 0;
            shelf_height = 0;
        }
        while y + h > self.height {
            if self.height >= MAX_RASTER_EDGE {
                return Err(full);
            }
            self.height = (self.height * 2).min(MAX_RASTER_EDGE);
            let texels = self.width as usize * self.height as usize;
            self.texels.resize(texels, 0);
        }
        let row = w as usize;
        for line in 0..h as usize {
            let from = line * row;
            let to = (y as usize + line) * self.width as usize + x as usize;
            self.texels[to..to + row].copy_from_slice(&raster.coverage[from..from + row]);
        }
        let slot = Slot { x, y, w, h };
        self.shelf = (x + w, y, shelf_height.max(h));
        self.slots.push(slot);
        Ok(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raster of `w` x `h` texels, every texel `value`.
    fn raster(w: u32, h: u32, value: u8) -> FineRaster {
        FineRaster {
            width: w,
            height: h,
            coverage: vec![value; (w * h) as usize],
        }
    }

    fn holds(atlas: &Atlas, slot: Slot, value: u8) -> bool {
        (slot.y..slot.y + slot.h)
            .flat_map(|y| (slot.x..slot.x + slot.w).map(move |x| (x, y)))
            .map(|(x, y)| (y * atlas.size().0 + x) as usize)
            .all(|at| atlas.texels()[at] == value)
    }

    #[test]
    fn rasters_are_packed_without_overlap_and_keep_their_texels_as_the_atlas_grows() {
        let mut atlas = Atlas::new(1, 40, 30, 0);
        assert_eq!(atlas.size(), (128, 64));
        let slots: Vec<(Slot, u8)> = (1..=12_u8)
            .map(|value| {
                let slot = atlas.insert(&raster(40, 30, value)).unwrap();
                (slot, value)
            })
            .collect();
        // Four shelves of three: 120 rows, from 64 doubled once.
        assert_eq!(atlas.size(), (128, 128));
        for (index, &(a, value)) in slots.iter().enumerate() {
            assert!(holds(&atlas, a, value), "{a:?}");
            for &(b, _) in &slots[index + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} and {b:?} overlap");
            }
        }
        assert_eq!(
            atlas.slots(),
            slots.iter().map(|(slot, _)| *slot).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_slot_s_raster_is_copied_out_whole() {
        let mut atlas = Atlas::new(1, 8, 8, 0);
        atlas.insert(&raster(5, 3, 1)).unwrap();
        let slot = atlas.insert(&raster(4, 2, 9)).unwrap();
        assert_eq!(atlas.raster(slot), raster(4, 2, 9));
    }

    #[test]
    fn the_atlas_is_wide_enough_for_all_rasters_within_the_largest_height() {
        // Rasters of 100 texels a row over all rows: 150 with room for the gaps.
        let area = u64::from(MAX_RASTER_EDGE) * 100;
        let mut atlas = Atlas::new(1, 40, 30, area);
        assert_eq!(atlas.size(), (256, MIN_EDGE));
        // Two rasters 100 texels wide to a shelf, 500 shelves of 16 rows.
        for _ in 0..500 * 2 {
            atlas.insert(&raster(100, 16, 1)).unwrap();
        }
        assert_eq!(atlas.size(), (256, MAX_RASTER_EDGE));
    }

    #[test]
    fn a_raster_wider_than_the_atlas_or_beyond_the_largest_height_is_refused() {
        let mut atlas = Atlas::new(1, 10, 10, 0);
        let width = atlas.size().0;
        let full = Err(AtlasError::Full {
            width,
            max_edge: MAX_RASTER_EDGE,
        });
        assert_eq!(atlas.insert(&raster(width + 1, 1, 1)), full);
        let mut tall = Atlas::new(2, 10, MAX_RASTER_EDGE, 0);
        tall.insert(&raster(10, MAX_RASTER_EDGE, 1)).unwrap();
        let width = tall.size().0;
        assert_eq!(
            tall.insert(&raster(width, 1, 1)),
            Err(AtlasError::Full {
                width,
                max_edge: MAX_RASTER_EDGE
            })
        );
    }

    #[test]
    fn an_atlas_is_crowded_past_half_its_largest_height_and_a_cleared_one_is_empty_again() {
        let mut atlas = Atlas::new(1, 10, 1000, 0);
        let width = atlas.size().0;
        atlas.insert(&raster(width, 4000, 7)).unwrap();
        assert!(!atlas.is_crowded());
        atlas.insert(&raster(width, 100, 7)).unwrap();
        assert!(atlas.is_crowded());
        atlas.clear(2);
        assert_eq!((atlas.id(), atlas.slots().len()), (2, 0));
        assert!(!atlas.is_crowded());
        assert!(atlas.texels().iter().all(|&texel| texel == 0));
        assert_eq!(
            atlas.insert(&raster(5, 5, 1)).unwrap(),
            Slot {
                x: 0,
                y: 0,
                w: 5,
                h: 5
            }
        );
    }
}
