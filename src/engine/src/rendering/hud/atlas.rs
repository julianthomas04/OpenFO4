//! The HUD art atlas: rasters of the HUD's frames, each made at the size and sub-pixel place it is
//! drawn at on the framebuffer, kept in one coverage texture (one byte per texel, the art's alpha)
//! and reused while a frame is drawn the same way again.
//!
//! A vector renderer computes coverage at the device size and position the art is drawn at, so its
//! edges are as sharp as anti-aliasing makes them. Stretching or shifting one raster by a linear
//! filter instead widens every edge by up to a pixel. So the HUD rasterises a frame per needed
//! size and sub-pixel phase ([`plan`]) and draws the raster texel for pixel. The size is held in
//! steps of [`SIZE_STEP_PX`] and the phase in steps of [`1 / PHASES_PER_PX`](PHASES_PER_PX), so a
//! frame drawn while it slides or grows needs a new raster only when it crosses a step.
//!
//! The cache ([`RasterCache`]) is bounded: its atlas has a fixed width and a budget of as many
//! rows; a frame that needs more grows the atlas by doubling its rows (texels keep their place, so
//! the quads already laid out stay valid), and the next frame then starts from an empty atlas.

use std::collections::HashMap;

use resvg::{tiny_skia, usvg};

use crate::rendering::svg_raster::{BadRasterSize, MAX_RASTER_EDGE, check_size};

/// Empty texels around every raster, so a filtered sample at a raster's edge reads nothing of a
/// neighbour.
const GUTTER: u32 = 1;
/// The narrowest atlas; small enough that a handful of icons does not waste memory.
const MIN_EDGE: u32 = 64;
/// The sub-pixel positions per framebuffer pixel a raster is made at, on each axis. A frame is
/// drawn within half a step, 1/16 px, of its exact place: below the 0.1 px the comparisons with the
/// original resolve, and finer than the quarter pixel common in glyph caches.
pub const PHASES_PER_PX: u32 = 8;
/// The step of the sizes a frame is rasterised at, counted from its unscaled size, in framebuffer
/// pixels at the frame's point farthest from its registration point: any point of a frame lies
/// within half a step, 1/32 px, of its exact place, and a frame at its unscaled size is exact. A
/// step moves an edge by a sixteenth of a pixel, a sixteenth of the 0.8 to 1.6 px an
/// anti-aliased edge spans, while the art grows by a pixel only over seconds of walking.
pub const SIZE_STEP_PX: f32 = 1.0 / 16.0;
/// Texels per pixel, on each axis, a raster is rendered at before each block is averaged into
/// one pixel. The rasteriser resolves edges only to a quarter pixel, which would put an edge up to
/// 1/8 px off its place; four times as fine puts it within 1/32 px.
const OVERSAMPLE: u32 = 4;
/// How many rasters of a frame's far size side by side the atlas is wide; the atlas holds about
/// the square of this many before it is emptied. Sliding needs [`PHASES_PER_PX`] rasters of each
/// icon look, so this keeps every phase of a few dozen looks.
const CACHE_SPAN: u32 = 16;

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
    #[error("the HUD art of one frame does not fit an atlas of {width} x {max_edge} texels")]
    Full { width: u32, max_edge: u32 },
    #[error("a HUD art frame cannot be rasterised: {0}")]
    Raster(#[from] BadRasterSize),
}

/// How far a scaled size may lie from a whole number of texels and still be that number. The
/// bounds pass through a few `f32` multiplications and subtractions, whose rounding error is
/// about 1e-7 of the size; a thousandth of a texel is above that and below anything an authored
/// size means.
const WHOLE_TEXEL_TOLERANCE: f32 = 1e-3;

fn whole_texels(size: f32) -> u32 {
    let nearest = size.round();
    if (size - nearest).abs() <= WHOLE_TEXEL_TOLERANCE {
        nearest as u32
    } else {
        size.ceil() as u32
    }
}

/// What tells two rasters apart: the frame, its size in steps and its sub-pixel phase.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RasterKey {
    /// The frame's index among all frames of the HUD art.
    pub frame: usize,
    /// The size in steps of [`SIZE_STEP_PX`] from the unscaled size.
    size_steps: i32,
    /// Where the left and top of the frame's bounds lie within their pixel, in
    /// 1 / [`PHASES_PER_PX`] pixels.
    phase: (u8, u8),
}

/// How a frame is drawn at one size and place: the raster it needs and the framebuffer pixel its
/// first texel covers.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RasterPlan {
    pub key: RasterKey,
    /// The framebuffer pixel of the raster's top-left texel (whole numbers).
    pub origin: (f32, f32),
    /// The raster's size in texels, which are framebuffer pixels.
    pub size: (u32, u32),
    /// Framebuffer pixels per symbol-local pixel, as held in steps.
    scale: f32,
    /// Where the left and top of the bounds lie within the raster's first texel, in pixels.
    offset: (f32, f32),
}

/// The pixel a coordinate `v` lies in once rounded to the nearest phase, and that phase.
fn split_phase(v: f32) -> (f32, u8) {
    let phases = PHASES_PER_PX as f32;
    let steps = (v * phases).round();
    let pixel = (steps / phases).floor();
    (pixel, (steps - pixel * phases) as u8)
}

/// The raster that draws a frame with symbol-local `bounds` (its registration point at the
/// origin) at `size` times its unscaled `base_scale` (framebuffer pixels per symbol-local pixel),
/// with its registration point at the framebuffer point `registration`: the size rounded to a
/// step of [`SIZE_STEP_PX`] at the bounds' farthest edge, counted from 1, and the bounds' top-left
/// corner rounded to a phase. `None` when there is nothing to draw: bounds without extent, a size
/// under one step or not a number, or a point that is not.
pub fn plan(
    frame: usize,
    bounds: [f32; 4],
    registration: (f32, f32),
    base_scale: f32,
    size: f32,
) -> Option<RasterPlan> {
    let [x_min, y_min, x_max, y_max] = bounds;
    let extent = bounds.iter().fold(0.0_f32, |far, edge| far.max(edge.abs())) * base_scale;
    let finite = extent.is_finite() && registration.0.is_finite() && registration.1.is_finite();
    if !finite || extent <= 0.0 {
        return None;
    }
    let step = SIZE_STEP_PX / extent;
    let size_steps = ((size - 1.0) / step).round();
    if !(size_steps.abs() <= i32::MAX as f32) {
        return None;
    }
    let size = 1.0 + size_steps * step;
    if !(size >= step) {
        return None;
    }
    let scale = base_scale * size;
    let (left, phase_x) = split_phase(registration.0 + x_min * scale);
    let (top, phase_y) = split_phase(registration.1 + y_min * scale);
    let offset = (
        f32::from(phase_x) / PHASES_PER_PX as f32,
        f32::from(phase_y) / PHASES_PER_PX as f32,
    );
    Some(RasterPlan {
        key: RasterKey {
            frame,
            size_steps: size_steps as i32,
            phase: (phase_x, phase_y),
        },
        origin: (left, top),
        size: (
            whole_texels(offset.0 + (x_max - x_min) * scale),
            whole_texels(offset.1 + (y_max - y_min) * scale),
        ),
        scale,
        offset,
    })
}

/// The largest raster a frame with symbol-local `bounds` needs at `scale`, at any phase.
pub fn largest_raster(bounds: [f32; 4], scale: f32) -> (u32, u32) {
    let [x_min, y_min, x_max, y_max] = bounds;
    (
        whole_texels((x_max - x_min) * scale) + 1,
        whole_texels((y_max - y_min) * scale) + 1,
    )
}

/// The coverage of a raster, row by row.
struct Raster {
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

/// The coverage of `tree`, whose frame spans `bounds`, rasterised as `plan` says: rendered
/// [`OVERSAMPLE`] times as fine and averaged back.
fn rasterise(
    tree: &usvg::Tree,
    bounds: [f32; 4],
    plan: &RasterPlan,
) -> Result<Raster, BadRasterSize> {
    let (width, height) = plan.size;
    check_size(width, height)?;
    let fine_width = width * OVERSAMPLE;
    let mut pixmap = tiny_skia::Pixmap::new(fine_width, height * OVERSAMPLE)
        .ok_or(BadRasterSize { width, height })?;
    let [x_min, y_min, x_max, y_max] = bounds;
    let oversample = OVERSAMPLE as f32;
    let transform = tiny_skia::Transform::from_row(
        (x_max - x_min) * plan.scale * oversample / tree.size().width(),
        0.0,
        0.0,
        (y_max - y_min) * plan.scale * oversample / tree.size().height(),
        plan.offset.0 * oversample,
        plan.offset.1 * oversample,
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let block = OVERSAMPLE as usize;
    let fine_row = fine_width as usize * 4;
    let mut coverage = vec![0; width as usize * height as usize];
    for (y, row) in coverage.chunks_exact_mut(width as usize).enumerate() {
        for (x, texel) in row.iter_mut().enumerate() {
            let sum: u32 = (0..block)
                .flat_map(|dy| (0..block).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| {
                    let at = (y * block + dy) * fine_row + (x * block + dx) * 4 + 3;
                    u32::from(pixmap.data()[at])
                })
                .sum();
            let samples = (block * block) as u32;
            *texel = ((sum + samples / 2) / samples) as u8;
        }
    }
    Ok(Raster {
        width,
        height,
        coverage,
    })
}

/// Which texels changed since a revision the GPU copy holds.
pub enum Changes<'a> {
    /// Everything: the atlas was emptied or its size changed.
    All,
    /// Only these rasters.
    Slots(Vec<&'a Slot>),
}

/// The coverage texels of the rasters, packed shelf by shelf into a fixed width, and what was
/// written when.
#[derive(Debug)]
pub struct Atlas {
    width: u32,
    height: u32,
    /// The rows the atlas has when empty and may keep across frames.
    budget: u32,
    coverage: Vec<u8>,
    /// Where the next raster goes: the left of the free part of the open shelf, its top and its
    /// height so far.
    shelf: (u32, u32, u32),
    /// Counts the writes, growths and emptyings, so a GPU copy knows what it lacks.
    revision: u64,
    /// The revision at which the atlas was last emptied.
    emptied: u64,
    /// Every raster written since, with the revision of its write.
    writes: Vec<(u64, Slot)>,
}

impl Atlas {
    /// An empty atlas `width` texels wide with as many rows, whose revisions continue after
    /// `revision`.
    pub fn new(width: u32, revision: u64) -> Self {
        let revision = revision + 1;
        Self {
            width,
            height: width,
            budget: width,
            coverage: vec![0; width as usize * width as usize],
            shelf: (GUTTER, GUTTER, 0),
            revision,
            emptied: revision,
            writes: Vec::new(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The texels, row by row.
    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What changed after `revision`.
    pub fn changes_since(&self, revision: u64) -> Changes<'_> {
        if revision < self.emptied {
            return Changes::All;
        }
        Changes::Slots(
            self.writes
                .iter()
                .filter(|(written, _)| *written > revision)
                .map(|(_, slot)| slot)
                .collect(),
        )
    }

    /// Whether the atlas grew past its budget of rows.
    fn over_budget(&self) -> bool {
        self.height > self.budget
    }

    /// Back to the empty atlas of the budget's size.
    fn empty(&mut self) {
        self.height = self.budget;
        self.coverage.clear();
        self.coverage
            .resize(self.width as usize * self.height as usize, 0);
        self.shelf = (GUTTER, GUTTER, 0);
        self.writes.clear();
        self.revision += 1;
        self.emptied = self.revision;
    }

    /// Puts `raster` into the next free place, doubling the rows while it does not fit, up to
    /// [`MAX_RASTER_EDGE`].
    fn insert(&mut self, raster: &Raster) -> Result<Slot, AtlasError> {
        let (w, h) = (raster.width, raster.height);
        let full = AtlasError::Full {
            width: self.width,
            max_edge: MAX_RASTER_EDGE,
        };
        if GUTTER + w + GUTTER > self.width {
            return Err(full);
        }
        let (mut x, mut y, mut shelf_height) = self.shelf;
        if x + w + GUTTER > self.width {
            y += shelf_height + GUTTER;
            x = GUTTER;
            shelf_height = 0;
        }
        while y + h + GUTTER > self.height {
            if self.height >= MAX_RASTER_EDGE {
                return Err(full);
            }
            self.height = (self.height * 2).min(MAX_RASTER_EDGE);
            self.coverage
                .resize(self.width as usize * self.height as usize, 0);
            self.revision += 1;
        }
        let slot = Slot { x, y, w, h };
        for (row, texels) in raster.coverage.chunks_exact(w as usize).enumerate() {
            let start = (y as usize + row) * self.width as usize + x as usize;
            self.coverage[start..start + w as usize].copy_from_slice(texels);
        }
        self.shelf = (x + w + GUTTER, y, shelf_height.max(h));
        self.revision += 1;
        self.writes.push((self.revision, slot));
        Ok(slot)
    }

    /// An atlas holding `coverage` as it is, for drawing tests.
    #[cfg(test)]
    pub fn holding(width: u32, height: u32, coverage: Vec<u8>) -> Self {
        assert_eq!(coverage.len(), width as usize * height as usize);
        Self {
            coverage,
            height,
            budget: height,
            ..Self::new(width, 0)
        }
    }
}

/// The rasters made for one framebuffer scale, by what tells them apart.
#[derive(Debug)]
pub struct RasterCache {
    /// Framebuffer pixels per stage pixel the rasters are made for.
    pub scale: f32,
    atlas: Atlas,
    entries: HashMap<RasterKey, Slot>,
}

impl RasterCache {
    /// An empty cache for the framebuffer `scale` whose atlas fits [`CACHE_SPAN`] of the widest
    /// of `largest` (the largest raster of each frame) side by side, revisions continuing after
    /// `revision`.
    pub fn new(
        scale: f32,
        largest: impl IntoIterator<Item = (u32, u32)>,
        revision: u64,
    ) -> Result<Self, AtlasError> {
        let mut widest = 0;
        for (width, height) in largest {
            check_size(width, height)?;
            widest = widest.max(width + GUTTER);
        }
        let width = (widest * CACHE_SPAN)
            .next_power_of_two()
            .clamp(MIN_EDGE, MAX_RASTER_EDGE);
        Ok(Self {
            scale,
            atlas: Atlas::new(width, revision),
            entries: HashMap::new(),
        })
    }

    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    /// Starts a frame: an atlas that grew past its budget in the last one is emptied, so the
    /// cache keeps to its budget but for the rasters of one frame.
    pub fn begin_frame(&mut self) {
        if self.atlas.over_budget() {
            self.entries.clear();
            self.atlas.empty();
        }
    }

    /// The raster `plan` needs of `tree` (its frame spanning `bounds`), made now unless the cache
    /// holds it. A raster that does not fit the empty atlas of the budget's size is refused
    /// before it is rendered.
    pub fn slot(
        &mut self,
        plan: &RasterPlan,
        tree: &usvg::Tree,
        bounds: [f32; 4],
    ) -> Result<Slot, AtlasError> {
        if let Some(&slot) = self.entries.get(&plan.key) {
            return Ok(slot);
        }
        let room = self.atlas.width - 2 * GUTTER;
        if plan.size.0 > room || plan.size.1 > room {
            return Err(AtlasError::Full {
                width: self.atlas.width,
                max_edge: MAX_RASTER_EDGE,
            });
        }
        let raster = rasterise(tree, bounds, plan)?;
        let slot = self.atlas.insert(&raster)?;
        self.entries.insert(plan.key, slot);
        Ok(slot)
    }

    /// How many rasters the cache holds.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the plans are built from values that are exact in binary"
)]
mod tests {
    use super::*;

    /// 8 x 4 symbol-local pixels with the registration point at their centre, the left half
    /// white.
    const HALF_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4" viewBox="-4 -2 8 4"><rect x="-4" y="-2" width="4" height="4" fill="white"/></svg>"#;
    const BOUNDS: [f32; 4] = [-4.0, -2.0, 4.0, 2.0];
    /// The unscaled scale of the tests: two framebuffer pixels per symbol-local pixel.
    const BASE: f32 = 2.0;
    /// One size step at [`BOUNDS`] and [`BASE`]: 1/16 px at the farthest edge, 8 px out.
    const STEP: f32 = SIZE_STEP_PX / 8.0;

    fn tree() -> usvg::Tree {
        usvg::Tree::from_data(HALF_SVG.as_bytes(), &usvg::Options::default()).unwrap()
    }

    fn cache() -> RasterCache {
        RasterCache::new(BASE, [largest_raster(BOUNDS, BASE)], 0).unwrap()
    }

    fn planned(registration: (f32, f32), size: f32) -> RasterPlan {
        plan(0, BOUNDS, registration, BASE, size).unwrap()
    }

    fn texel(atlas: &Atlas, x: u32, y: u32) -> u8 {
        atlas.coverage()[(y * atlas.size().0 + x) as usize]
    }

    #[test]
    fn a_frame_on_whole_pixels_is_rasterised_texel_for_pixel_at_its_exact_size() {
        let plan = planned((10.0, 10.0), 1.0);
        assert_eq!(plan.origin, (2.0, 6.0));
        assert_eq!(plan.size, (16, 8));
        let mut cache = cache();
        let slot = cache.slot(&plan, &tree(), BOUNDS).unwrap();
        let atlas = cache.atlas();
        assert_eq!(texel(atlas, slot.x + 7, slot.y + 4), 255);
        assert_eq!(texel(atlas, slot.x + 8, slot.y + 4), 0);
        assert_eq!(texel(atlas, slot.x - 1, slot.y + 4), 0);
        let covered: usize = atlas
            .coverage()
            .iter()
            .map(|&alpha| usize::from(alpha == 255))
            .sum();
        assert_eq!(covered, 8 * 8);
    }

    #[test]
    fn a_frame_between_pixels_is_rasterised_at_its_phase_with_the_edge_pixels_partly_covered() {
        let plan = planned((10.5, 10.375), 1.0);
        assert_eq!(plan.origin, (2.0, 6.0));
        assert_eq!(plan.size, (17, 9));
        let mut cache = cache();
        let slot = cache.slot(&plan, &tree(), BOUNDS).unwrap();
        let atlas = cache.atlas();
        let row = slot.y + 4;
        let left = texel(atlas, slot.x, row);
        let right_edge = texel(atlas, slot.x + 8, row);
        assert!(left.abs_diff(128) <= 1, "{left}");
        assert!(right_edge.abs_diff(128) <= 1, "{right_edge}");
        assert_eq!(texel(atlas, slot.x + 7, row), 255);
        // An eighth of a pixel, finer than the rasteriser's own quarter.
        let top = texel(atlas, slot.x + 4, slot.y);
        assert!(top.abs_diff(159) <= 1, "{top}");
    }

    #[test]
    fn a_place_is_rounded_to_the_nearest_eighth_of_a_pixel_and_a_size_to_its_step() {
        let exact = planned((10.0, 10.0), 1.0);
        assert_eq!(planned((10.06, 10.0), 1.0).key, exact.key);
        assert_ne!(planned((10.07, 10.0), 1.0).key, exact.key);
        assert_eq!(planned((10.0, 10.0), 1.0 + STEP * 0.49).key, exact.key);
        let beyond = planned((10.0, 10.0), 1.0 + STEP * 0.51);
        assert_ne!(beyond.key, exact.key);
        assert_eq!(beyond.scale, BASE * (1.0 + STEP));
    }

    #[test]
    fn the_unscaled_size_is_drawn_exactly() {
        let unscaled = planned((10.0, 10.0), 1.0);
        assert_eq!(unscaled.scale, BASE);
        let odd = plan(0, BOUNDS, (10.0, 10.0), 1.37, 1.0).unwrap();
        assert_eq!(odd.scale, 1.37);
    }

    #[test]
    fn nothing_is_planned_without_a_size_or_a_place() {
        for size in [0.0, -1.0, f32::NAN, f32::INFINITY, STEP * 0.3] {
            assert_eq!(plan(0, BOUNDS, (10.0, 10.0), BASE, size), None, "{size}");
        }
        assert_eq!(plan(0, BOUNDS, (f32::NAN, 10.0), BASE, 1.0), None);
        assert_eq!(plan(0, [0.0; 4], (10.0, 10.0), BASE, 1.0), None);
    }

    #[test]
    fn the_same_plan_is_rasterised_once_and_written_once() {
        let mut cache = cache();
        let plan = planned((10.0, 10.0), 1.0);
        let first = cache.slot(&plan, &tree(), BOUNDS).unwrap();
        let revision = cache.atlas().revision();
        assert_eq!(cache.slot(&plan, &tree(), BOUNDS).unwrap(), first);
        assert_eq!(cache.atlas().revision(), revision);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_gpu_copy_learns_only_the_rasters_written_after_its_revision() {
        let mut cache = cache();
        let held = cache.atlas().revision();
        assert!(
            matches!(cache.atlas().changes_since(held), Changes::Slots(slots) if slots.is_empty())
        );
        assert!(matches!(
            cache.atlas().changes_since(held - 1),
            Changes::All
        ));
        let slot = cache
            .slot(&planned((10.0, 10.0), 1.0), &tree(), BOUNDS)
            .unwrap();
        assert!(
            matches!(cache.atlas().changes_since(held), Changes::Slots(slots) if slots == [&slot])
        );
    }

    #[test]
    fn rasters_beyond_the_budget_grow_the_atlas_for_the_frame_and_empty_it_at_the_next() {
        let mut cache = cache();
        let budget = cache.atlas().size();
        let mut made = Vec::new();
        let mut size = 0.5;
        while cache.atlas().size() == budget {
            size += 0.025;
            let plan = planned((10.0, 10.0), size);
            made.push((plan, cache.slot(&plan, &tree(), BOUNDS).unwrap()));
        }
        let grown = cache.atlas().size();
        assert_eq!(grown, (budget.0, budget.1 * 2));
        let coverage = |atlas: &Atlas, slot: &Slot| -> u32 {
            (slot.y..slot.y + slot.h)
                .flat_map(|y| (slot.x..slot.x + slot.w).map(move |x| (x, y)))
                .map(|(x, y)| u32::from(texel(atlas, x, y)))
                .sum()
        };
        for (plan, slot) in &made {
            assert_eq!((slot.w, slot.h), plan.size);
            let ink = coverage(cache.atlas(), slot) as f32 / 255.0;
            let expected = (4.0 * plan.scale) * (4.0 * plan.scale);
            assert!(
                (ink - expected).abs() < 0.5,
                "{plan:?}: {ink} vs {expected}"
            );
        }
        let revision = cache.atlas().revision();
        cache.begin_frame();
        assert_eq!(cache.atlas().size(), budget);
        assert_eq!(cache.len(), 0);
        assert!(matches!(
            cache.atlas().changes_since(revision),
            Changes::All
        ));
        assert!(cache.atlas().coverage().iter().all(|&alpha| alpha == 0));
        let (plan, _) = made[made.len() - 1];
        let again = cache.slot(&plan, &tree(), BOUNDS).unwrap();
        let ink = coverage(cache.atlas(), &again) as f32 / 255.0;
        assert!((ink - (4.0 * plan.scale).powi(2)).abs() < 0.5, "{ink}");
        cache.begin_frame();
        assert_eq!(cache.len(), 1, "an atlas within its budget is kept");
    }

    #[test]
    fn rasters_never_touch_and_keep_a_gutter_inside_the_atlas() {
        let mut cache = cache();
        let slots: Vec<Slot> = (0..40_u8)
            .map(|index| {
                let index = f32::from(index);
                let plan = planned((10.0 + index / 8.0, 10.0), 0.5 + index * 0.05);
                cache.slot(&plan, &tree(), BOUNDS).unwrap()
            })
            .collect();
        let (width, height) = cache.atlas().size();
        for (index, a) in slots.iter().enumerate() {
            assert!(a.x >= GUTTER && a.y >= GUTTER, "{a:?}");
            assert!(
                a.x + a.w + GUTTER <= width && a.y + a.h + GUTTER <= height,
                "{a:?}"
            );
            for b in &slots[index + 1..] {
                let apart = a.x + a.w + GUTTER <= b.x
                    || b.x + b.w + GUTTER <= a.x
                    || a.y + a.h + GUTTER <= b.y
                    || b.y + b.h + GUTTER <= a.y;
                assert!(apart, "{a:?} and {b:?} touch");
            }
        }
    }

    #[test]
    fn a_raster_wider_than_the_atlas_is_refused_before_it_is_rendered() {
        let mut cache = cache();
        let width = cache.atlas().size().0;
        let wide = planned((0.0, 0.0), width as f32 / 16.0);
        assert_eq!(
            cache.slot(&wide, &tree(), BOUNDS),
            Err(AtlasError::Full {
                width,
                max_edge: MAX_RASTER_EDGE
            })
        );
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn a_frame_too_large_to_rasterise_refuses_the_cache() {
        let error = RasterCache::new(BASE, [largest_raster(BOUNDS, 10_000.0)], 0).unwrap_err();
        assert!(matches!(error, AtlasError::Raster(_)), "{error}");
    }

    #[test]
    fn the_atlas_is_wide_enough_for_its_span_of_the_widest_frame() {
        let cache = RasterCache::new(1.0, [(10, 5), (30, 20)], 0).unwrap();
        assert_eq!(cache.atlas().size(), (512, 512));
        let small = RasterCache::new(1.0, [(1, 1)], 0).unwrap();
        assert_eq!(small.atlas().size(), (MIN_EDGE, MIN_EDGE));
    }
}
