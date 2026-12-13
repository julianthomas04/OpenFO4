//! The terrain heightfield against the per-cell triangle meshes it replaces, on a block of real
//! exterior cells around Sanctuary, CPU only.
//!
//! Ignored by default (needs an installation). Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib terrain_field::real_cell_tests -- --ignored --nocapture`;
//! `OPENFO4_DB` names another `data.db`.
//!
//! The heightfield differs from the meshes in one way only: where two cells share an edge sample
//! it takes the smaller cell's height, while each mesh keeps its own. A quad's height is linear in
//! its corner samples, so the two colliders can differ by at most the largest disagreement between
//! neighbouring cells' edge samples.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::Vec3;
use rapier3d::prelude::*;

use super::build_groups;
use super::reference::build_terrain_shape;
use crate::assets::db::DbClient;
use crate::assets::db::test_support::installed_database;
use crate::assets::types::terrain::build_cell_cpu;
use crate::sim::collision::{
    TERRAIN_QUAD_UNITS, TERRAIN_QUADS_PER_SIDE, TERRAIN_SAMPLES_PER_SIDE, TerrainColliderSpec,
};
use crate::sim::{CELL_SIZE_WORLD, CellGrid, grid_origin};

const COMMONWEALTH: &str = "00003C:Fallout4.esm";
const SANCTUARY: CellGrid = (-20, 22);
/// Cells around Sanctuary on each side.
const BLOCK_RADIUS: i32 = 2;
const RANDOM_POINTS_PER_CELL: usize = 4_000;
/// Sample points closer than this to a quad line are moved away from it.
const QUAD_LINE_MARGIN: f32 = 0.01;
/// Above every surface.
const RAY_START_HEIGHT: f32 = 10_000.0;
/// What the colliders may differ by beyond the edge disagreement: `f32` rounding of rays cast from
/// `RAY_START_HEIGHT` and of the two pose transforms.
const RAY_NOISE: f32 = 0.01;

type CellHeights = HashMap<CellGrid, Arc<[f32]>>;

fn load_block(db: &DbClient) -> CellHeights {
    let mut cells = CellHeights::new();
    for gx in SANCTUARY.0 - BLOCK_RADIUS..=SANCTUARY.0 + BLOCK_RADIUS {
        for gy in SANCTUARY.1 - BLOCK_RADIUS..=SANCTUARY.1 + BLOCK_RADIUS {
            let Ok(cell) = db.get_cell(gx, gy, COMMONWEALTH) else {
                continue;
            };
            let Some(cell_key) = cell.form_key else {
                continue;
            };
            let Ok(landscape) = db.get_landscape(&cell_key, gx, gy) else {
                continue;
            };
            let cpu = build_cell_cpu(&landscape, &HashMap::new()).unwrap();
            let heights = cpu
                .vertices
                .iter()
                .map(|vertex| vertex.position[1])
                .collect();
            cells.insert((gx, gy), heights);
        }
    }
    cells
}

fn sorted_grids(cells: &CellHeights) -> Vec<CellGrid> {
    let mut grids: Vec<CellGrid> = cells.keys().copied().collect();
    grids.sort_unstable();
    grids
}

/// The largest difference between the edge samples two neighbouring cells both carry.
fn max_edge_disagreement(cells: &CellHeights) -> f32 {
    let side = TERRAIN_SAMPLES_PER_SIDE;
    let last = side - 1;
    let mut worst = 0.0f32;
    let mut report = |what: &str, grid: CellGrid, differences: Vec<f32>| {
        let max = differences.iter().copied().fold(0.0f32, f32::max);
        let mean = differences.iter().sum::<f32>() / differences.len() as f32;
        println!("  {what} of {grid:?}: max {max:.4}, mean {mean:.4} over {side} samples");
        worst = worst.max(max);
    };
    for (gx, gy) in sorted_grids(cells) {
        let heights = &cells[&(gx, gy)];
        if let Some(east) = cells.get(&(gx + 1, gy)) {
            let differences = (0..side)
                .map(|sy| (heights[last * side + sy] - east[sy]).abs())
                .collect();
            report("east edge", (gx, gy), differences);
        }
        if let Some(north) = cells.get(&(gx, gy + 1)) {
            let differences = (0..side)
                .map(|sx| (heights[sx * side + last] - north[sx * side]).abs())
                .collect();
            report("north edge", (gx, gy), differences);
        }
    }
    worst
}

/// A deterministic stream of values in `[0, 1)`.
struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Moves a cell-local coordinate off the nearest quad line, towards the middle of its quad so it
/// stays inside the cell. The triangle mesh can miss a vertical ray that lands exactly on a shared
/// triangle edge, which the heightfield does not.
fn off_quad_line(local: f32) -> f32 {
    let from_lower_line = local.rem_euclid(TERRAIN_QUAD_UNITS);
    let lower_line = local - from_lower_line;
    if from_lower_line < QUAD_LINE_MARGIN {
        lower_line + 2.0 * QUAD_LINE_MARGIN
    } else if TERRAIN_QUAD_UNITS - from_lower_line < QUAD_LINE_MARGIN {
        lower_line + TERRAIN_QUAD_UNITS - 2.0 * QUAD_LINE_MARGIN
    } else {
        local
    }
}

/// Every quad centre of `grid` and `RANDOM_POINTS_PER_CELL` random points, in world x and z.
fn sample_points(grid: CellGrid, rng: &mut Rng) -> Vec<(f32, f32)> {
    let origin = grid_origin(grid);
    let centres = (0..TERRAIN_QUADS_PER_SIDE).flat_map(|qx| {
        (0..TERRAIN_QUADS_PER_SIDE).map(move |qy| {
            (
                origin.x + (qx as f32 + 0.5) * TERRAIN_QUAD_UNITS,
                origin.z - (qy as f32 + 0.5) * TERRAIN_QUAD_UNITS,
            )
        })
    });
    let random: Vec<_> = (0..RANDOM_POINTS_PER_CELL)
        .map(|_| {
            (
                origin.x + off_quad_line(rng.unit() * CELL_SIZE_WORLD),
                origin.z - off_quad_line(rng.unit() * CELL_SIZE_WORLD),
            )
        })
        .collect();
    centres.chain(random).collect()
}

fn surface_height(shape: &SharedShape, pose: &Pose, x: f32, z: f32) -> Option<f32> {
    let ray = Ray::new(Vec3::new(x, RAY_START_HEIGHT, z), Vec3::NEG_Y);
    shape
        .cast_ray(pose, &ray, 2.0 * RAY_START_HEIGHT, true)
        .map(|time| RAY_START_HEIGHT - time)
}

fn timed<T>(build: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let built = build();
    (built, started.elapsed())
}

fn serialized_bytes(shape: &SharedShape) -> usize {
    bincode::serialize(shape).unwrap().len()
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
fn the_heightfield_of_real_cells_matches_their_triangle_meshes() {
    let db = installed_database();
    let cells = load_block(&db);
    assert!(
        cells.len() >= 4,
        "only {} cells around {SANCTUARY:?} have land",
        cells.len()
    );
    println!("{} cells with land around {SANCTUARY:?}", cells.len());

    println!("edge disagreement between neighbouring cells (engine units):");
    let edge_disagreement = max_edge_disagreement(&cells);
    println!("worst edge disagreement: {edge_disagreement:.4}");

    println!("per cell: build time and bincode size, heightfield vs triangle mesh");
    let mut meshes = HashMap::new();
    for grid in sorted_grids(&cells) {
        let heights = &cells[&grid];
        let (mut alone, field_time) =
            timed(|| build_groups(&HashMap::from([(grid, heights.clone())])));
        let field = alone.remove(0).shape;
        let spec = TerrainColliderSpec {
            heights: heights.clone(),
        };
        let (mesh, mesh_time) = timed(|| build_terrain_shape(&spec).unwrap());
        println!(
            "  {grid:?}: heightfield {field_time:?}, {} B; trimesh {mesh_time:?}, {} B",
            serialized_bytes(&field),
            serialized_bytes(&mesh),
        );
        meshes.insert(grid, mesh);
    }

    let group = {
        let mut groups = build_groups(&cells);
        assert_eq!(groups.len(), 1, "the block should be one connected group");
        groups.remove(0)
    };
    println!(
        "merged group of {} cells: bincode {} B",
        group.cells.len(),
        serialized_bytes(&group.shape)
    );

    let mut rng = Rng(0x00C0_FFEE);
    let mut worst = 0.0f32;
    let mut compared = 0usize;
    for grid in sorted_grids(&cells) {
        let mesh_pose = Pose::from_translation(grid_origin(grid));
        for (x, z) in sample_points(grid, &mut rng) {
            let field_height = surface_height(&group.shape, &group.pose, x, z);
            let mesh_height = surface_height(&meshes[&grid], &mesh_pose, x, z);
            let (Some(field_height), Some(mesh_height)) = (field_height, mesh_height) else {
                panic!(
                    "no surface at ({x}, {z}) of {grid:?}: heightfield {field_height:?}, trimesh {mesh_height:?}"
                );
            };
            worst = worst.max((field_height - mesh_height).abs());
            compared += 1;
        }
    }
    println!("{compared} rays: worst heightfield vs trimesh height difference {worst:.4}");

    assert!(
        worst <= edge_disagreement + RAY_NOISE,
        "heights differ by {worst}, beyond the edge disagreement {edge_disagreement} plus {RAY_NOISE}"
    );
}
