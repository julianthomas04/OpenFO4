//! The collision of the loaded exterior terrain: one parry heightfield per group of neighbouring
//! cells instead of one triangle mesh per cell.
//!
//! A heightfield per cell would leave a wall at every seam (parry tilts the rim edges of a field
//! that has no neighbour), so the cells of a group share one field. Groups are the 8-connected
//! components of the loaded cells, not one box around everything: after a teleport the old and
//! the new ring coexist for a while, and a single box would span the world between them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::sync::{Arc, OnceLock};

use glam::{Quat, Vec3};
use rapier3d::parry::shape::{HeightField, HeightFieldCellStatus, HeightFieldFlags};
use rapier3d::parry::utils::Array2;
use rapier3d::prelude::*;

use super::bake::TRIMESH_FLAGS;
use super::collision::{
    TERRAIN_QUAD_UNITS, TERRAIN_QUADS_PER_SIDE, TERRAIN_SAMPLES_PER_SIDE, TerrainColliderSpec,
    TerrainSpecError,
};
use super::{CELL_SIZE_WORLD, CellGrid, grid_origin};

/// The heights of every loaded cell and the colliders built from them. Heights change only when
/// a cell arrives or leaves; the colliders are rebuilt by [`sync`](Self::sync), once per frame.
#[derive(Default)]
pub(super) struct TerrainField {
    cells: HashMap<CellGrid, Arc<[f32]>>,
    installed: Vec<InstalledGroup>,
    dirty: bool,
}

struct InstalledGroup {
    /// Sorted, so a later group finds its predecessor by binary search.
    cells: Vec<CellGrid>,
    /// The heights the shape was built from, parallel to `cells`.
    heights: Vec<Arc<[f32]>>,
    handle: ColliderHandle,
}

impl InstalledGroup {
    /// True when `members` are this group's cells and none of their heights changed.
    fn is_built_from(&self, members: &[CellGrid], cells: &HashMap<CellGrid, Arc<[f32]>>) -> bool {
        self.cells == members
            && self
                .heights
                .iter()
                .zip(members)
                .all(|(built, grid)| Arc::ptr_eq(built, &cells[grid]) || **built == *cells[grid])
    }
}

impl TerrainField {
    /// Adds or replaces the terrain of `grid`. Parry builds from the heights unchecked, so a
    /// spec that does not [`validate`](TerrainColliderSpec::validate) is rejected and the cell
    /// keeps whatever terrain it had.
    pub fn set_cell(
        &mut self,
        grid: CellGrid,
        terrain: &TerrainColliderSpec,
    ) -> Result<(), TerrainSpecError> {
        terrain.validate()?;
        self.cells.insert(grid, terrain.heights.clone());
        self.dirty = true;
        Ok(())
    }

    /// Removes the terrain of `grid`; its world bounds, or `None` when it had none.
    pub fn remove_cell(&mut self, grid: CellGrid) -> Option<Aabb> {
        let heights = self.cells.remove(&grid)?;
        self.dirty = true;
        Some(cell_bounds(grid, &heights))
    }

    /// Brings the world's terrain colliders in line with the loaded cells; true when it changed
    /// the world. A group whose cells and heights are as installed is left completely alone: no
    /// rebuild, no shape swap, so the bodies resting on it keep sleeping however many cells load
    /// or leave elsewhere. A changed group that shares a cell with an installed one keeps that
    /// collider and swaps the shape (a body resting on it stays put, bench: 4e-5 units), which
    /// wakes the bodies in contact with it; anything else is inserted or removed.
    /// `terrain_colliders` is kept equal to the handles installed.
    pub fn sync(
        &mut self,
        world: &mut PhysicsWorld,
        terrain_colliders: &mut HashSet<ColliderHandle>,
    ) -> bool {
        if !self.dirty {
            return false;
        }
        self.dirty = false;
        let mut changed = false;
        let mut previous = std::mem::take(&mut self.installed);
        let groups = connected_groups(self.cells.keys().copied());
        tracing::debug!(
            "terrain: {} group(s) from {} cell(s)",
            groups.len(),
            self.cells.len()
        );
        for members in groups {
            if let Some(index) = previous.iter().position(|installed| {
                installed.is_built_from(&members, &self.cells)
                    && world.colliders.contains(installed.handle)
            }) {
                self.installed.push(previous.remove(index));
                continue;
            }
            changed = true;
            let heights = members
                .iter()
                .map(|grid| self.cells[grid].clone())
                .collect();
            let group = build_group(&self.cells, members);
            let inherited = take_overlapping(&mut previous, &group.cells).and_then(|handle| {
                if replace_in_place(world, handle, &group) {
                    Some(handle)
                } else {
                    terrain_colliders.remove(&handle);
                    None
                }
            });
            let handle = inherited.unwrap_or_else(|| {
                let handle = world.insert_collider(
                    ColliderBuilder::new(group.shape.clone()).position(group.pose),
                    None,
                );
                terrain_colliders.insert(handle);
                handle
            });
            self.installed.push(InstalledGroup {
                cells: group.cells,
                heights,
                handle,
            });
        }
        for stale in previous {
            changed = true;
            terrain_colliders.remove(&stale.handle);
            world.remove_collider(stale.handle);
        }
        changed
    }
}

/// The installed group that shares a cell with `cells`, taken out of `previous`.
fn take_overlapping(
    previous: &mut Vec<InstalledGroup>,
    cells: &[CellGrid],
) -> Option<ColliderHandle> {
    let index = previous.iter().position(|installed| {
        installed
            .cells
            .iter()
            .any(|cell| cells.binary_search(cell).is_ok())
    })?;
    Some(previous.remove(index).handle)
}

/// Gives the collider `handle` the shape and pose of `group`; false when it is gone from the
/// world (the audit removes colliders it finds non-finite).
fn replace_in_place(
    world: &mut PhysicsWorld,
    handle: ColliderHandle,
    group: &TerrainGroup,
) -> bool {
    let Some(collider) = world.colliders.get_mut(handle) else {
        return false;
    };
    collider.set_shape(group.shape.clone());
    collider.set_position(group.pose);
    true
}

/// One connected group of loaded cells as a single collider.
pub struct TerrainGroup {
    /// The group's cells, ascending.
    pub cells: Vec<CellGrid>,
    pub shape: SharedShape,
    pub pose: Pose,
}

/// One collider per 8-connected group of `cells`, ordered by their smallest cell.
#[allow(
    clippy::implicit_hasher,
    reason = "the loaded cells are one default-hasher map; generalising it would change the API"
)]
pub fn build_groups(cells: &HashMap<CellGrid, Arc<[f32]>>) -> Vec<TerrainGroup> {
    connected_groups(cells.keys().copied())
        .into_iter()
        .map(|members| build_group(cells, members))
        .collect()
}

/// The 8-connected components of `cells`, each ascending, ordered by their first cell.
fn connected_groups(cells: impl IntoIterator<Item = CellGrid>) -> Vec<Vec<CellGrid>> {
    let mut remaining: BTreeSet<CellGrid> = cells.into_iter().collect();
    let mut groups = Vec::new();
    while let Some(start) = remaining.pop_first() {
        let mut members = vec![start];
        let mut frontier = vec![start];
        while let Some((gx, gy)) = frontier.pop() {
            for neighbour in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (gx + dx, gy + dy))) {
                if remaining.remove(&neighbour) {
                    members.push(neighbour);
                    frontier.push(neighbour);
                }
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    groups
}

/// The heightfield over the bounding box of `members` (ascending).
///
/// Samples are laid out as `data[sx + sy * samples_x]` over the box, which parry reads as rows
/// along +Z and columns along +X, so the field is turned 90 degrees about +Y: its default split
/// then runs along the same diagonal as the renderer's triangles, and the pseudo-normals at the
/// internal edges are those of the render mesh (the per-cell `ZIGZAG_SUBDIVISION` flag has the
/// right heights but wrong edge cones on three quarters of the triangles).
///
/// A sample shared by two cells takes the height of the smaller cell. A sample no member touches
/// takes the group's mean height; quads of cells that are not members are removed, so those
/// filled samples never form a surface.
fn build_group(cells: &HashMap<CellGrid, Arc<[f32]>>, members: Vec<CellGrid>) -> TerrainGroup {
    let side = TERRAIN_SAMPLES_PER_SIDE;
    let quads = TERRAIN_QUADS_PER_SIDE;
    let (min_x, max_x) = members
        .iter()
        .fold((i32::MAX, i32::MIN), |(lo, hi), &(gx, _)| {
            (lo.min(gx), hi.max(gx))
        });
    let (min_y, max_y) = members
        .iter()
        .fold((i32::MAX, i32::MIN), |(lo, hi), &(_, gy)| {
            (lo.min(gy), hi.max(gy))
        });
    let samples_x = (max_x - min_x) as usize * quads + side;
    let samples_y = (max_y - min_y) as usize * quads + side;

    let mut heights = vec![0.0f32; samples_x * samples_y];
    let mut owned = vec![false; samples_x * samples_y];
    for &(gx, gy) in &members {
        let cell = &cells[&(gx, gy)];
        let (base_x, base_y) = ((gx - min_x) as usize * quads, (gy - min_y) as usize * quads);
        for sx in 0..side {
            for sy in 0..side {
                let slot = (base_x + sx) + (base_y + sy) * samples_x;
                if !owned[slot] {
                    owned[slot] = true;
                    heights[slot] = cell[sx * side + sy];
                }
            }
        }
    }
    let owned_count = owned.iter().filter(|&&is_owned| is_owned).count();
    let mean = (heights
        .iter()
        .zip(&owned)
        .filter(|&(_, &is_owned)| is_owned)
        .map(|(&height, _)| f64::from(height))
        .sum::<f64>()
        / owned_count as f64) as f32;
    for (height, &is_owned) in heights.iter_mut().zip(&owned) {
        if !is_owned {
            *height = mean;
        }
    }

    let extent_x = (samples_x - 1) as f32 * TERRAIN_QUAD_UNITS;
    let extent_y = (samples_y - 1) as f32 * TERRAIN_QUAD_UNITS;
    let mut field = HeightField::with_flags(
        Array2::new(samples_x, samples_y, heights),
        Vec3::new(extent_y, 1.0, extent_x),
        HeightFieldFlags::FIX_INTERNAL_EDGES,
    );
    for quad_x in 0..samples_x - 1 {
        for quad_y in 0..samples_y - 1 {
            let owner = (
                min_x + (quad_x / quads) as i32,
                min_y + (quad_y / quads) as i32,
            );
            if members.binary_search(&owner).is_err() {
                field.set_cell_status(quad_x, quad_y, HeightFieldCellStatus::CELL_REMOVED);
            }
        }
    }

    let centre = grid_origin((min_x, min_y)) + Vec3::new(extent_x / 2.0, 0.0, -extent_y / 2.0);
    TerrainGroup {
        cells: members,
        shape: SharedShape::new(field),
        pose: Pose::from_parts(centre, Quat::from_rotation_y(FRAC_PI_2)),
    }
}

// TEMP(terrain-compare): the per-cell triangle mesh the heightfield replaces, kept for the
// OPENFO4_TERRAIN_COLLIDER=trimesh comparison and as the test reference. When the switch is
// removed, `TERRAIN_TRIMESH_FLAGS`, `terrain_mesh` and `build_terrain_shape` below move to
// test-only code: the unit tests and tests/integration/terrain_collider_real_cell.rs use them
// as the reference.

/// TEMP(terrain-compare): which collider the terrain gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TerrainColliderMode {
    Heightfield,
    /// One triangle mesh per cell, built at load without a disk cache.
    Trimesh,
}

impl TerrainColliderMode {
    const ENV_VAR: &'static str = "OPENFO4_TERRAIN_COLLIDER";

    /// `trimesh` selects the triangle meshes; anything else, or nothing, the heightfield.
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("trimesh") => Self::Trimesh,
            _ => Self::Heightfield,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Heightfield => "heightfield",
            Self::Trimesh => "trimesh",
        }
    }

    /// The mode of this run: the variable is read once, and the mode logged once.
    pub fn current() -> Self {
        static MODE: OnceLock<TerrainColliderMode> = OnceLock::new();
        *MODE.get_or_init(|| {
            let mode = Self::parse(std::env::var(Self::ENV_VAR).ok().as_deref());
            tracing::info!("terrain collider mode: {}", mode.name());
            mode
        })
    }
}

/// TEMP(terrain-compare): when the switch is removed this moves to test-only code: the unit
/// tests and `tests/integration/terrain_collider_real_cell.rs` use it as the reference.
///
/// Terrain additionally gets `ORIENTED`, which computes outward pseudo-normals for a
/// heightmap-derived mesh with consistent winding. It was meant to push a body whose centre
/// crossed the surface back out, but measured on a standalone probe it has no such effect: a
/// body below the surface falls through with or without the flag.
const TERRAIN_TRIMESH_FLAGS: TriMeshFlags = TRIMESH_FLAGS.union(TriMeshFlags::ORIENTED);

#[derive(Debug, thiserror::Error)]
pub enum TerrainShapeError {
    #[error("terrain heights are unusable: {0}")]
    Spec(#[from] TerrainSpecError),
    #[error("trimesh construction failed: {0}")]
    Trimesh(TriMeshBuilderError),
}

/// TEMP(terrain-compare): when the switch is removed this moves to test-only code: the unit
/// tests and `tests/integration/terrain_collider_real_cell.rs` use it as the reference.
///
/// The vertices and triangles of a cell's terrain in cell-local space (origin at the south-west
/// corner, height as given), laid out exactly as the renderer's terrain mesh: vertex
/// `sx * 33 + sy`, and per quad the triangles `(i00, i10, i01)` and `(i10, i11, i01)`.
fn terrain_mesh(heights: &[f32]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let side = TERRAIN_SAMPLES_PER_SIDE;
    let vertices = heights
        .iter()
        .enumerate()
        .map(|(index, &height)| {
            let (sx, sy) = (index / side, index % side);
            Vec3::new(
                sx as f32 * TERRAIN_QUAD_UNITS,
                height,
                -(sy as f32 * TERRAIN_QUAD_UNITS),
            )
        })
        .collect();
    let mut indices = Vec::with_capacity(TERRAIN_QUADS_PER_SIDE * TERRAIN_QUADS_PER_SIDE * 2);
    for sx in 0..TERRAIN_QUADS_PER_SIDE {
        for sy in 0..TERRAIN_QUADS_PER_SIDE {
            let at = |dx: usize, dy: usize| ((sx + dx) * side + sy + dy) as u32;
            indices.push([at(0, 0), at(1, 0), at(0, 1)]);
            indices.push([at(1, 0), at(1, 1), at(0, 1)]);
        }
    }
    (vertices, indices)
}

/// TEMP(terrain-compare): when the switch is removed this moves to test-only code: the unit
/// tests and `tests/integration/terrain_collider_real_cell.rs` use it as the reference.
///
/// The terrain trimesh of one cell in cell-local space: its collider sits at
/// [`grid_origin`]. The heights are validated first because parry builds its BVH from them
/// unchecked, which aborts the process (`panic = "abort"`) on a NaN.
pub fn build_terrain_shape(
    terrain: &TerrainColliderSpec,
) -> Result<SharedShape, TerrainShapeError> {
    terrain.validate()?;
    let (vertices, indices) = terrain_mesh(&terrain.heights);
    SharedShape::trimesh_with_flags(vertices, indices, TERRAIN_TRIMESH_FLAGS)
        .map_err(TerrainShapeError::Trimesh)
}

/// The world-space box around the terrain of `grid`.
fn cell_bounds(grid: CellGrid, heights: &[f32]) -> Aabb {
    let (low, high) = heights.iter().fold(
        (f32::INFINITY, f32::NEG_INFINITY),
        |(low, high), &height| (low.min(height), high.max(height)),
    );
    let origin = grid_origin(grid);
    Aabb::new(
        Vec3::new(origin.x, low, origin.z - CELL_SIZE_WORLD),
        Vec3::new(origin.x + CELL_SIZE_WORLD, high, origin.z),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::landscapes::Landscape;
    use crate::assets::types::terrain::{TerrainCellCpu, build_cell_cpu};
    use crate::sim::dynamic_body::{DYN_ANGULAR_DAMPING, DYN_LINEAR_DAMPING, body_builder};
    use crate::sim::physics::engine_world;

    const SIDE: usize = TERRAIN_SAMPLES_PER_SIDE;
    const QUADS: i32 = TERRAIN_QUADS_PER_SIDE as i32;
    /// Engine units per height level: the renderer decodes 8 Bethesda units per delta step and
    /// scales them by 0.1.
    const LEVEL: f32 = 0.8;
    const SLOPE_LEVELS_PER_SAMPLE: i32 = 4;
    /// Above every surface of the fixtures.
    const TOP: f32 = 1_000.0;

    /// Height in levels at global sample coordinates, so neighbouring cells agree on shared edges.
    type Level = fn(i32, i32) -> i32;

    fn hash(x: i32, y: i32) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^ (h >> 12)
    }

    /// Rolling hills with noise: no two neighbouring quads share a diagonal's orientation by
    /// accident, so a mismatched split shows in the heights.
    fn hills(x: i32, y: i32) -> i32 {
        let (fx, fy) = (x as f32, y as f32);
        let rolling = 5.0 * (fx * 0.37).sin() * (fy * 0.29).cos() + 2.0 * ((fx + fy) * 0.83).sin();
        (rolling + (hash(x, y) % 3) as f32).round() as i32
    }

    fn plain(_: i32, _: i32) -> i32 {
        12
    }

    /// Rises along +X, about 14 degrees.
    fn slope(x: i32, _: i32) -> i32 {
        12 + SLOPE_LEVELS_PER_SAMPLE * x
    }

    /// The `landscapes.vertex_height_map` of `grid`: an offset, then 33 x 33 deltas in rows of
    /// constant y, the first column accumulating down the rows.
    fn landscape(grid: CellGrid, level: Level) -> Landscape {
        let at =
            |sx: usize, sy: usize| level(grid.0 * QUADS + sx as i32, grid.1 * QUADS + sy as i32);
        let mut blob = (at(0, 0) as f32).to_le_bytes().to_vec();
        for sy in 0..SIDE {
            for sx in 0..SIDE {
                let previous = match (sx, sy) {
                    (0, 0) => at(0, 0),
                    (0, _) => at(0, sy - 1),
                    _ => at(sx - 1, sy),
                };
                blob.push((at(sx, sy) - previous) as i8 as u8);
            }
        }
        Landscape {
            form_key: None,
            editor_id: None,
            cell: "cell".into(),
            grid_x: grid.0,
            grid_y: grid.1,
            vertex_height_map: Some(blob),
            vertex_colors: None,
            layers: None,
            flags: None,
        }
    }

    fn render_cell(grid: CellGrid, level: Level) -> TerrainCellCpu {
        build_cell_cpu(&landscape(grid, level), &HashMap::new()).unwrap()
    }

    /// What the streamer hands the physics: the heights of the rendered vertices.
    fn heights_of(cpu: &TerrainCellCpu) -> Arc<[f32]> {
        cpu.vertices
            .iter()
            .map(|vertex| vertex.position[1])
            .collect()
    }

    fn loaded(cells: &[CellGrid], level: Level) -> HashMap<CellGrid, Arc<[f32]>> {
        cells
            .iter()
            .map(|&grid| (grid, heights_of(&render_cell(grid, level))))
            .collect()
    }

    fn only_group(cells: &HashMap<CellGrid, Arc<[f32]>>) -> TerrainGroup {
        let mut groups = build_groups(cells);
        assert_eq!(groups.len(), 1, "expected one connected group");
        groups.remove(0)
    }

    /// The per-cell triangle mesh the heightfield replaces, from the same heights.
    fn cell_trimesh(grid: CellGrid, heights: &Arc<[f32]>) -> (SharedShape, Pose) {
        let spec = TerrainColliderSpec {
            heights: heights.clone(),
        };
        (
            build_terrain_shape(&spec).unwrap(),
            Pose::from_translation(grid_origin(grid)),
        )
    }

    fn surface(shape: &SharedShape, pose: &Pose, x: f32, z: f32) -> Option<(f32, Vec3)> {
        let ray = Ray::new(Vec3::new(x, TOP, z), -Vec3::Y);
        shape
            .cast_ray_and_get_normal(pose, &ray, 2.0 * TOP, true)
            .map(|hit| (TOP - hit.time_of_impact, hit.normal))
    }

    /// Centres of the 32 x 32 quads of `grid`, in world x and z.
    fn quad_centres(grid: CellGrid) -> impl Iterator<Item = (f32, f32)> {
        let origin = grid_origin(grid);
        (0..TERRAIN_QUADS_PER_SIDE).flat_map(move |qx| {
            (0..TERRAIN_QUADS_PER_SIDE).map(move |qy| {
                (
                    origin.x + (qx as f32 + 0.5) * TERRAIN_QUAD_UNITS,
                    origin.z - (qy as f32 + 0.5) * TERRAIN_QUAD_UNITS,
                )
            })
        })
    }

    struct Rng(u64);

    impl Rng {
        fn unit(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    fn triangle_key(corners: [Vec3; 3]) -> [[i32; 3]; 3] {
        let mut key = corners.map(|corner| {
            [corner.x, corner.y, corner.z].map(|coordinate| (coordinate * 100.0).round() as i32)
        });
        key.sort_unstable();
        key
    }

    #[test]
    fn only_the_word_trimesh_selects_the_triangle_meshes() {
        let parse = TerrainColliderMode::parse;
        assert_eq!(parse(Some("trimesh")), TerrainColliderMode::Trimesh);
        assert_eq!(parse(None), TerrainColliderMode::Heightfield);
        assert_eq!(parse(Some("heightfield")), TerrainColliderMode::Heightfield);
        assert_eq!(parse(Some("Trimesh ")), TerrainColliderMode::Heightfield);
    }

    #[test]
    fn the_heightfield_has_the_triangles_of_the_render_mesh() {
        let grid = (2, -1);
        let cpu = render_cell(grid, hills);
        let render: HashSet<_> = cpu
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                triangle_key(
                    [0, 1, 2]
                        .map(|corner| Vec3::from(cpu.vertices[triangle[corner] as usize].position)),
                )
            })
            .collect();
        let group = only_group(&HashMap::from([(grid, heights_of(&cpu))]));
        let field = group.shape.as_heightfield().unwrap();

        let (rows, columns) = field.num_cells_ij();
        let collider: HashSet<_> = (0..(rows * columns * 2) as u32)
            .filter_map(|id| field.triangle_at_id(id))
            .map(|triangle| {
                triangle_key(
                    [triangle.a, triangle.b, triangle.c].map(|p| group.pose.transform_point(p)),
                )
            })
            .collect();

        assert_eq!(
            render.len(),
            2 * TERRAIN_QUADS_PER_SIDE * TERRAIN_QUADS_PER_SIDE
        );
        assert_eq!(collider, render);
    }

    #[test]
    fn the_height_and_normal_under_random_points_match_the_triangle_mesh() {
        let grid = (1, 2);
        let cells = loaded(&[grid], hills);
        let group = only_group(&cells);
        let (mesh, mesh_pose) = cell_trimesh(grid, &cells[&grid]);
        let origin = grid_origin(grid);
        let mut rng = Rng(0x00C0_FFEE);

        for _ in 0..2_000 {
            let x = origin.x + (0.001 + 0.998 * rng.unit()) * CELL_SIZE_WORLD;
            let z = origin.z - (0.001 + 0.998 * rng.unit()) * CELL_SIZE_WORLD;
            let (mesh_y, mesh_normal) = surface(&mesh, &mesh_pose, x, z).expect("mesh hit");
            let (field_y, field_normal) =
                surface(&group.shape, &group.pose, x, z).expect("field hit");
            assert!(
                (field_y - mesh_y).abs() < 1e-3,
                "({x}, {z}): {field_y} vs {mesh_y}"
            );
            assert!(
                field_normal.dot(mesh_normal) > 0.9999,
                "({x}, {z}): {field_normal} vs {mesh_normal}"
            );
        }
    }

    #[test]
    fn loaded_cells_have_no_holes_and_unloaded_cells_inside_the_box_are_removed() {
        let cells = loaded(&[(0, 0), (1, 0), (1, 1)], hills);
        let group = only_group(&cells);

        for grid in [(0, 0), (1, 0), (1, 1), (0, 1)] {
            let is_loaded = cells.contains_key(&grid);
            for (x, z) in quad_centres(grid) {
                assert_eq!(
                    surface(&group.shape, &group.pose, x, z).is_some(),
                    is_loaded,
                    "cell {grid:?} at ({x}, {z})"
                );
            }
        }
    }

    #[test]
    fn cells_that_touch_only_at_a_corner_share_a_collider_and_distant_ones_do_not() {
        let diagonal = loaded(&[(0, 0), (1, 1)], hills);
        assert_eq!(build_groups(&diagonal).len(), 1);

        let apart = loaded(&[(0, 0), (10, 10)], hills);
        let groups = build_groups(&apart);
        assert_eq!(groups.len(), 2);
        for group in &groups {
            assert_eq!(group.cells.len(), 1);
            assert_eq!(
                group.shape.as_heightfield().unwrap().num_cells_ij(),
                (TERRAIN_QUADS_PER_SIDE, TERRAIN_QUADS_PER_SIDE)
            );
        }
    }

    #[test]
    fn a_group_inside_the_box_of_another_owns_its_own_cells() {
        let chain = [(0, 0), (1, 1), (2, 2), (3, 3)];
        let enclosed = (0, 3);
        let mut grids = chain.to_vec();
        grids.push(enclosed);
        let groups = build_groups(&loaded(&grids, hills));
        assert_eq!(groups.len(), 2);
        let (outer, inner) = (&groups[0], &groups[1]);
        assert_eq!(inner.cells, vec![enclosed]);

        let (x, z) = quad_centres(enclosed).next().unwrap();
        assert!(surface(&outer.shape, &outer.pose, x, z).is_none());
        assert!(surface(&inner.shape, &inner.pose, x, z).is_some());
        let (x, z) = quad_centres((1, 1)).next().unwrap();
        assert!(surface(&outer.shape, &outer.pose, x, z).is_some());
        assert!(surface(&inner.shape, &inner.pose, x, z).is_none());
    }

    #[test]
    fn a_sample_no_cell_touches_takes_the_mean_height_of_the_group() {
        let cells = loaded(&[(0, 0), (1, 1)], hills);
        let group = only_group(&cells);
        let mut owned: HashMap<(i32, i32), f32> = HashMap::new();
        for (&(gx, gy), heights) in &cells {
            for sx in 0..SIDE {
                for sy in 0..SIDE {
                    owned.insert(
                        (gx * QUADS + sx as i32, gy * QUADS + sy as i32),
                        heights[sx * SIDE + sy],
                    );
                }
            }
        }
        let mean = owned.values().map(|&h| f64::from(h)).sum::<f64>() / owned.len() as f64;

        let field = group.shape.as_heightfield().unwrap();
        let samples_y = 2 * TERRAIN_QUADS_PER_SIDE + 1;
        let corner_of_unloaded_cell = field.heights()[(0, samples_y - 1)];

        assert!(!owned.contains_key(&(0, 2 * QUADS)));
        assert!((f64::from(corner_of_unloaded_cell) - mean).abs() < 1e-3);
    }

    #[test]
    fn a_sample_shared_by_two_cells_takes_the_height_of_the_smaller_cell() {
        let cells = HashMap::from([
            ((0, 0), TerrainColliderSpec::flat(10.0).heights),
            ((1, 0), TerrainColliderSpec::flat(20.0).heights),
        ]);
        let group = only_group(&cells);
        let field = group.shape.as_heightfield().unwrap();
        let heights = field.heights();

        assert_eq!(heights[(TERRAIN_QUADS_PER_SIDE, 5)], 10.0);
        assert_eq!(heights[(TERRAIN_QUADS_PER_SIDE + 1, 5)], 20.0);
    }

    fn world_with(colliders: impl IntoIterator<Item = (SharedShape, Pose)>) -> PhysicsWorld {
        let mut world = engine_world();
        for (shape, pose) in colliders {
            world.insert_collider(ColliderBuilder::new(shape).position(pose), None);
        }
        world.step();
        world
    }

    fn heightfield_world(cells: &HashMap<CellGrid, Arc<[f32]>>) -> PhysicsWorld {
        let mut world = engine_world();
        let mut field = TerrainField::default();
        for (&grid, heights) in cells {
            field
                .set_cell(
                    grid,
                    &TerrainColliderSpec {
                        heights: heights.clone(),
                    },
                )
                .unwrap();
        }
        field.sync(&mut world, &mut HashSet::new());
        world.step();
        world
    }

    fn trimesh_world(cells: &HashMap<CellGrid, Arc<[f32]>>) -> PhysicsWorld {
        world_with(
            cells
                .iter()
                .map(|(&grid, heights)| cell_trimesh(grid, heights)),
        )
    }

    fn static_surface_y(world: &PhysicsWorld, x: f32, z: f32) -> f32 {
        let ray = Ray::new(Vec3::new(x, TOP, z), -Vec3::Y);
        world
            .cast_ray(&ray, 2.0 * TOP, true, QueryFilter::exclude_dynamic())
            .map_or(f32::NAN, |(_, toi)| TOP - toi)
    }

    fn add_body(
        world: &mut PhysicsWorld,
        collider: ColliderBuilder,
        at: Vec3,
        velocity: Vec3,
        lock_rotations: bool,
    ) -> RigidBodyHandle {
        let mut body = body_builder(
            RigidBodyType::Dynamic,
            DYN_LINEAR_DAMPING,
            DYN_ANGULAR_DAMPING,
        )
        .translation(at)
        .linvel(velocity)
        .can_sleep(false);
        if lock_rotations {
            body = body.lock_rotations();
        }
        world.insert(body, collider).0
    }

    #[test]
    fn a_box_comes_to_rest_on_a_slope_where_it_rests_on_the_triangle_mesh() {
        let cells = loaded(&[(0, 0), (1, 0)], slope);
        let (x, z) = (200.37, -114.77);
        let rest = |mut world: PhysicsWorld| {
            let y = static_surface_y(&world, x, z) + 4.0;
            let body = add_body(
                &mut world,
                ColliderBuilder::cuboid(3.0, 3.0, 3.0),
                Vec3::new(x, y, z),
                Vec3::ZERO,
                false,
            );
            for _ in 0..300 {
                world.step();
            }
            let position = world.bodies[body].translation();
            let clearance = position.y - static_surface_y(&world, position.x, position.z);
            (
                position,
                *world.bodies[body].rotation(),
                world.bodies[body].linvel().length(),
                clearance,
            )
        };

        let (mesh_position, mesh_rotation, _, mesh_clearance) = rest(trimesh_world(&cells));
        let (field_position, field_rotation, field_speed, field_clearance) =
            rest(heightfield_world(&cells));

        assert!(field_speed < 0.2, "still moving at {field_speed}");
        assert!(
            field_clearance > 2.5,
            "sank to {field_clearance} above the surface"
        );
        assert!(
            field_position.distance(mesh_position) < 0.15,
            "{field_position} vs {mesh_position}, speed {field_speed}"
        );
        assert!(field_rotation.angle_between(mesh_rotation) < 0.01);
        assert!((field_clearance - mesh_clearance).abs() < 0.02);
    }

    #[derive(Clone, Copy, Debug)]
    enum Mover {
        Cuboid,
        Capsule,
    }

    struct SeamSample {
        x: f32,
        vy: f32,
        /// Centre minus half height minus the ground under the centre.
        clearance: f32,
    }

    /// A frictionless body sliding +X at 300 u/s from 260 units before the seam between the two
    /// cells, rotations locked.
    fn slide_across_the_seam(
        world: &mut PhysicsWorld,
        rise_per_unit: f32,
        mover: Mover,
    ) -> Vec<SeamSample> {
        let (builder, half_height) = match mover {
            Mover::Cuboid => (ColliderBuilder::cuboid(3.0, 3.0, 3.0), 3.0),
            Mover::Capsule => (ColliderBuilder::capsule_y(3.8, 2.5), 6.3),
        };
        let builder = builder
            .friction(0.0)
            .friction_combine_rule(CoefficientCombineRule::Min);
        let speed = 300.0;
        let (start_x, z) = (
            CELL_SIZE_WORLD - 260.0 + 0.37,
            -9.0 * TERRAIN_QUAD_UNITS + 0.23,
        );
        let start_y = static_surface_y(world, start_x, z) + half_height + 0.02;
        let body = add_body(
            world,
            builder,
            Vec3::new(start_x, start_y, z),
            Vec3::new(speed, speed * rise_per_unit, 0.0),
            true,
        );
        (0..150)
            .map(|_| {
                world.step();
                let position = world.bodies[body].translation();
                SeamSample {
                    x: position.x,
                    vy: world.bodies[body].linvel().y,
                    clearance: position.y
                        - half_height
                        - static_surface_y(world, position.x, position.z),
                }
            })
            .collect()
    }

    /// Largest vertical-velocity change per step and range of the clearance within 40 units of
    /// the seam.
    fn seam_window(samples: &[SeamSample]) -> (f32, f32) {
        let in_window = |sample: &&SeamSample| (sample.x - CELL_SIZE_WORLD).abs() <= 40.0;
        let window: Vec<&SeamSample> = samples.iter().filter(in_window).collect();
        assert!(window.len() > 2, "the body never reached the seam");
        let max_dvy = window
            .windows(2)
            .map(|pair| (pair[1].vy - pair[0].vy).abs())
            .fold(0.0, f32::max);
        let (low, high) = window
            .iter()
            .fold((f32::MAX, f32::MIN), |(low, high), sample| {
                (low.min(sample.clearance), high.max(sample.clearance))
            });
        (max_dvy, high - low)
    }

    /// Ports the standalone bench's seam scenario: on the triangle mesh a body crosses the seam
    /// without a bump; one heightfield per cell stops a box dead and throws a capsule 114 u/s.
    #[test]
    fn a_box_and_a_capsule_slide_across_a_seam_between_two_cells_as_on_the_triangle_mesh() {
        let rise_per_unit = (SLOPE_LEVELS_PER_SAMPLE as f32 * LEVEL) / TERRAIN_QUAD_UNITS;
        for (ground, level, rise) in [
            ("plain", plain as Level, 0.0),
            ("slope", slope as Level, rise_per_unit),
        ] {
            let cells = loaded(&[(0, 0), (1, 0)], level);
            for mover in [Mover::Cuboid, Mover::Capsule] {
                let reference = slide_across_the_seam(&mut trimesh_world(&cells), rise, mover);
                let candidate = slide_across_the_seam(&mut heightfield_world(&cells), rise, mover);
                let ((reference_dvy, reference_range), (candidate_dvy, candidate_range)) =
                    (seam_window(&reference), seam_window(&candidate));
                let context = format!("{mover:?} on {ground}");

                assert!(
                    candidate_dvy <= reference_dvy + 0.05,
                    "{context}: dvy {candidate_dvy} vs {reference_dvy}"
                );
                assert!(
                    candidate_range <= reference_range + 0.01,
                    "{context}: clearance {candidate_range} vs {reference_range}"
                );
                let (candidate_x, reference_x) =
                    (candidate.last().unwrap().x, reference.last().unwrap().x);
                assert!(
                    (candidate_x - reference_x).abs() <= 2.0,
                    "{context}: x {candidate_x} vs {reference_x}"
                );
            }
        }
    }

    #[test]
    fn a_group_that_grows_keeps_its_collider_and_a_new_group_gets_its_own() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        assert!(field.sync(&mut world, &mut terrain_colliders));
        let first = *terrain_colliders.iter().next().unwrap();

        field
            .set_cell((-1, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);
        assert_eq!(terrain_colliders, HashSet::from([first]));
        assert_eq!(world.colliders.len(), 1);

        field
            .set_cell((5, 5), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);
        assert!(terrain_colliders.contains(&first));
        assert_eq!(terrain_colliders.len(), 2);
        assert_eq!(world.colliders.len(), 2);
    }

    #[test]
    fn groups_that_join_leave_one_collider_and_the_last_cell_leaving_removes_it() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        for grid in [(0, 0), (2, 0)] {
            field
                .set_cell(grid, &TerrainColliderSpec::flat(0.0))
                .unwrap();
        }
        field.sync(&mut world, &mut terrain_colliders);
        assert_eq!(world.colliders.len(), 2);

        field
            .set_cell((1, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);
        assert_eq!(world.colliders.len(), 1);
        assert_eq!(terrain_colliders.len(), 1);

        for grid in [(0, 0), (1, 0), (2, 0)] {
            field.remove_cell(grid);
        }
        field.sync(&mut world, &mut terrain_colliders);
        assert_eq!(world.colliders.len(), 0);
        assert!(terrain_colliders.is_empty());
    }

    #[test]
    fn a_clean_field_does_not_touch_the_world() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        assert!(!field.sync(&mut world, &mut terrain_colliders));
        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        assert!(field.sync(&mut world, &mut terrain_colliders));
        assert!(!field.sync(&mut world, &mut terrain_colliders));
    }

    #[test]
    fn a_group_whose_cells_and_heights_are_unchanged_is_not_reported_as_a_change() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);

        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        assert!(!field.sync(&mut world, &mut terrain_colliders));

        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(2.0))
            .unwrap();
        assert!(field.sync(&mut world, &mut terrain_colliders));
        world.step();
        assert!((static_surface_y(&world, 100.0, -100.0) - 2.0).abs() < 1e-3);
    }

    #[test]
    fn a_collider_the_audit_removed_is_inserted_again_for_an_unchanged_group() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);
        let gone = *terrain_colliders.iter().next().unwrap();
        world.remove_collider(gone);

        field
            .set_cell((5, 5), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        assert!(field.sync(&mut world, &mut terrain_colliders));

        assert_eq!(world.colliders.len(), 2);
        assert_eq!(terrain_colliders.len(), 2);
        assert!(!terrain_colliders.contains(&gone));
    }

    #[test]
    fn terrain_with_unusable_heights_is_rejected_and_the_cell_keeps_its_terrain() {
        let mut world = engine_world();
        let mut terrain_colliders = HashSet::new();
        let mut field = TerrainField::default();
        field
            .set_cell((0, 0), &TerrainColliderSpec::flat(0.0))
            .unwrap();
        field.sync(&mut world, &mut terrain_colliders);

        let short = TerrainColliderSpec {
            heights: vec![0.0; SIDE * SIDE - 1].into(),
        };
        assert!(matches!(
            field.set_cell((0, 0), &short),
            Err(TerrainSpecError::SampleCount { .. })
        ));
        let mut heights = vec![0.0; SIDE * SIDE];
        heights[7] = f32::NAN;
        let not_finite = TerrainColliderSpec {
            heights: heights.into(),
        };
        assert!(matches!(
            field.set_cell((1, 0), &not_finite),
            Err(TerrainSpecError::NonFiniteHeight { index: 7, .. })
        ));

        assert!(!field.sync(&mut world, &mut terrain_colliders));
        assert_eq!(world.colliders.len(), 1);
    }

    #[test]
    fn removing_a_cell_reports_its_world_bounds_and_an_unknown_cell_reports_none() {
        let mut field = TerrainField::default();
        let mut heights = vec![3.0; SIDE * SIDE];
        heights[10] = -2.0;
        heights[20] = 9.0;
        field
            .set_cell(
                (2, 1),
                &TerrainColliderSpec {
                    heights: heights.into(),
                },
            )
            .unwrap();

        assert!(field.remove_cell((7, 7)).is_none());
        let bounds = field.remove_cell((2, 1)).unwrap();

        assert_eq!(
            bounds.mins,
            Vec3::new(2.0 * CELL_SIZE_WORLD, -2.0, -2.0 * CELL_SIZE_WORLD)
        );
        assert_eq!(
            bounds.maxs,
            Vec3::new(3.0 * CELL_SIZE_WORLD, 9.0, -CELL_SIZE_WORLD)
        );
    }
}
