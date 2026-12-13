//! The per-cell triangle mesh the heightfield replaces, kept as the reference the heightfield is
//! tested against.

use glam::Vec3;
use rapier3d::prelude::*;

use crate::sim::bake::TRIMESH_FLAGS;
use crate::sim::collision::{
    TERRAIN_QUAD_UNITS, TERRAIN_QUADS_PER_SIDE, TERRAIN_SAMPLES_PER_SIDE, TerrainColliderSpec,
    TerrainSpecError,
};

/// Terrain additionally gets `ORIENTED`, which computes outward pseudo-normals for a
/// heightmap-derived mesh with consistent winding. It was meant to push a body whose centre
/// crossed the surface back out, but measured on a standalone probe it has no such effect: a
/// body below the surface falls through with or without the flag.
const TERRAIN_TRIMESH_FLAGS: TriMeshFlags = TRIMESH_FLAGS.union(TriMeshFlags::ORIENTED);

#[derive(Debug, thiserror::Error)]
pub(super) enum TerrainShapeError {
    #[error("terrain heights are unusable: {0}")]
    Spec(#[from] TerrainSpecError),
    #[error("trimesh construction failed: {0}")]
    Trimesh(TriMeshBuilderError),
}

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

/// The terrain trimesh of one cell in cell-local space: its collider sits at
/// [`grid_origin`](crate::sim::grid_origin). The heights are validated first because parry
/// builds its BVH from them unchecked, which aborts the process (`panic = "abort"`) on a NaN.
pub(super) fn build_terrain_shape(
    terrain: &TerrainColliderSpec,
) -> Result<SharedShape, TerrainShapeError> {
    terrain.validate()?;
    let (vertices, indices) = terrain_mesh(&terrain.heights);
    SharedShape::trimesh_with_flags(vertices, indices, TERRAIN_TRIMESH_FLAGS)
        .map_err(TerrainShapeError::Trimesh)
}
