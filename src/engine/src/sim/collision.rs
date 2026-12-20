//! CPU-side collision specs: pure data (glam + serde only) so the streaming
//! worker thread can parse sidecars and assemble batches without touching
//! rapier. The sim turns these into colliders in `physics.rs`.

use std::sync::Arc;

use anyhow::Context;
use glam::{Quat, Vec3};

use super::CELL_SIZE_WORLD;
use super::water_materials::WaterBodyProps;
use crate::assets::db::collision_layers::{LayerSolidity, PlayerCollisionLayers};
use crate::assets::types::model_repose::file_of;
use crate::assets::types::terrain::{TERRAIN_QUADS, TERRAIN_VERTS};
use crate::bethesda_space::ENGINE_UNITS_PER_METER;

/// One collision shape in a GLB's local space. Sidecar writers already
/// applied the engine convention (Y-up, x0.1 scale, Z negated), so these
/// compose with the same REFR world transform the renderer uses.
#[derive(Debug, Clone)]
pub enum ColShape {
    Box {
        center: Vec3,
        rotation: Quat,
        half_extents: Vec3,
    },
    Sphere {
        center: Vec3,
        radius: f32,
    },
    /// `height` is the full capsule height including both caps (Godot
    /// `CapsuleShape3D` convention — what both sidecar writers emit).
    Capsule {
        center: Vec3,
        rotation: Quat,
        radius: f32,
        height: f32,
    },
    /// The collision surface is the hull grown by `radius` (Havok's convex radius), in the same
    /// unit as the vertices; 0.0 = the bare hull.
    Convex {
        center: Vec3,
        rotation: Quat,
        vertices: Vec<Vec3>,
        radius: f32,
    },
    Trimesh {
        vertices: Vec<Vec3>,
        indices: Vec<[u32; 3]>,
    },
}

/// A collision shape plus the model node that owns it. Vertices stay in
/// model space at the rest pose; `joint` is the animated joint the shape
/// follows, resolved from `node` once the model's skeleton is known.
#[derive(Debug, Clone)]
pub struct PartShape {
    pub shape: ColShape,
    /// Owning node name from the sidecar; `None` for sidecars without node data.
    pub node: Option<String>,
    /// Index of the animated joint carrying the shape; `None` = static.
    pub joint: Option<u16>,
    /// CRC-32 of the lowercased MATT name from the sidecar; 0 = none.
    pub material: u32,
}

/// World placement of one REFR (uniform scale only — REFR scale is a single
/// float; shape data is pre-scaled at collider build time because rapier
/// poses carry no scale).
#[derive(Debug, Clone)]
pub struct Placement {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: f32,
    /// REFR form key ("001ED5:Fallout4.esm") — the game-wide unique
    /// placement id, attribution only (never a cache key).
    pub ref_key: Option<String>,
    /// The REFR's raw XRGD ragdoll pose (see `ragdoll_pose`); used only when
    /// the mesh is ragdoll-capable.
    pub ragdoll_pose: Option<Arc<[u8]>>,
    /// Set for the parts of an assembled weapon: where this part sits relative
    /// to the REFR. All parts of one REFR share its pose and `ref_key` and
    /// form one compound body.
    pub part_local: Option<PartLocal>,
}

/// A weapon part's pose relative to its REFR, translation unscaled (the
/// placement's scale applies to it, like the REFR scales the whole weapon).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartLocal {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl Placement {
    /// Whether every number a collider pose is built from is finite. A degenerate REFR scale
    /// decomposes to a NaN rotation; a collider with a NaN pose has a NaN broad-phase centre,
    /// which makes parry's binned BVH build index past its last bin.
    pub fn is_finite(&self) -> bool {
        self.translation.is_finite()
            && self.rotation.is_finite()
            && self.scale.is_finite()
            && self
                .part_local
                .is_none_or(|local| local.translation.is_finite() && local.rotation.is_finite())
    }
}

/// All placements of one mesh path within a cell. Carries only the cheap
/// metadata (dynamic/mass, from the `collision` table's promoted columns); the
/// shapes themselves are loaded lazily at bake time, and only on a cold
/// `cache/physics` miss — a warm launch bakes from `.colbin` and never reads the
/// shape BLOB. See `ShapeBakeCache::bake_cell` and the loader passed to it.
pub struct ObjectColliderGroup {
    /// GLB mesh path — the shape-cache key, the lazy shape-loader key, and the
    /// diagnostics label.
    pub path: String,
    pub placements: Vec<Placement>,
    /// Havok dynamic-body flag from the `.col.json` sidecar (the installer
    /// derives it from the FO4 packfile's dyn-motion/dyn-inertia arrays). When
    /// true, every placement of this mesh becomes a rapier rigid body rather
    /// than a static collider.
    pub dynamic: bool,
    /// Body mass (engine units) when `dynamic`; `None` falls back to rapier's
    /// shape-volume × default density.
    pub mass: Option<f32>,
    /// Full path of the loose `.col.json` carrying the v2 `bodies`/`constraints`
    /// when the manifest marks the mesh ragdoll-capable. The streaming worker
    /// parses it while baking the cell (`ShapeBakeCache::bake_cell`); the sim never reads it.
    pub ragdoll_sidecar: Option<String>,
    /// Collision layer and materials of the dynamic body (manifest row element 4); `None` for a
    /// manifest written before water data existed or for a static mesh.
    pub water: Option<Arc<WaterBodyProps>>,
    /// A static mesh whose placements with a form key become fixed, entity-tracked bodies that
    /// never simulate (a pick-upable item), so the sim can remove one reference at a time.
    /// Never set together with `dynamic`.
    pub pinned: bool,
}

/// The cheap per-mesh collision metadata read at cell-assembly time: enough to
/// decide whether a mesh has collision at all and whether it is a dynamic body,
/// without touching the (potentially multi-MB) shape BLOB.
#[derive(Clone)]
pub struct CollisionMeta {
    pub dynamic: bool,
    pub mass: Option<f32>,
    /// The sidecar carries v2 ragdoll `bodies` (manifest row element 3).
    pub ragdoll: bool,
    /// The sidecar's top-level `water` object (manifest row element 4), present for dynamic meshes.
    pub water: Option<Arc<WaterBodyProps>>,
}

/// Terrain samples along one cell edge.
pub const TERRAIN_SAMPLES_PER_SIDE: usize = TERRAIN_VERTS;
/// Terrain quads along one cell edge.
pub const TERRAIN_QUADS_PER_SIDE: usize = TERRAIN_QUADS;
/// Terrain samples of one cell.
pub const TERRAIN_SAMPLE_COUNT: usize = TERRAIN_SAMPLES_PER_SIDE * TERRAIN_SAMPLES_PER_SIDE;
/// Engine units between two neighbouring terrain samples.
pub const TERRAIN_QUAD_UNITS: f32 = CELL_SIZE_WORLD / TERRAIN_QUADS_PER_SIDE as f32;

/// The heights of one exterior cell's terrain, in engine units, copied from the vertices the
/// renderer uploads so collision matches the visual. Sample `(sx, sy)` is at index
/// `sx * TERRAIN_SAMPLES_PER_SIDE + sy`; `sx` runs along +X and `sy` along -Z (grid +Y), from the
/// cell's south-west corner. Where the cell sits comes from the command that installs it.
#[derive(Clone, Debug)]
pub struct TerrainColliderSpec {
    pub heights: Arc<[f32]>,
}

#[derive(Debug, thiserror::Error)]
pub enum TerrainSpecError {
    #[error("terrain has {len} heights, expected {}", TERRAIN_SAMPLE_COUNT)]
    SampleCount { len: usize },
    #[error("terrain height {index} is {value}")]
    NonFiniteHeight { index: usize, value: f32 },
}

impl TerrainColliderSpec {
    /// A cell whose terrain is level at `height`.
    #[cfg(test)]
    pub fn flat(height: f32) -> Self {
        Self {
            heights: vec![height; TERRAIN_SAMPLE_COUNT].into(),
        }
    }

    /// Whether the heights can become a collider: parry indexes and builds from them unchecked,
    /// which aborts the process (`panic = "abort"`) on a malformed or NaN input.
    pub fn validate(&self) -> Result<(), TerrainSpecError> {
        if self.heights.len() != TERRAIN_SAMPLE_COUNT {
            return Err(TerrainSpecError::SampleCount {
                len: self.heights.len(),
            });
        }
        match self.heights.iter().position(|height| !height.is_finite()) {
            Some(index) => Err(TerrainSpecError::NonFiniteHeight {
                index,
                value: self.heights[index],
            }),
            None => Ok(()),
        }
    }
}

/// How a cell's ground is represented in its collision batch. `Absent` is a cell with no LAND
/// anywhere in its worldspace chain (or an interior): its ground, if any, is its objects.
/// `Failed` is a cell whose LAND exists but could not be turned into collision.
#[derive(Default)]
pub enum TerrainCollision {
    Present(TerrainColliderSpec),
    #[default]
    Absent,
    Failed,
}

impl TerrainCollision {
    /// The terrain of a cell whose objects failed to load: terrain stays walkable ground, but a
    /// landless cell stood on its objects and so has no ground left.
    #[must_use]
    pub fn without_objects(self) -> Self {
        match self {
            Self::Absent => Self::Failed,
            terrain => terrain,
        }
    }
}

/// A static box a placed reference's primitive makes (a collision marker), in engine space with
/// the reference's scale already applied: it has no mesh, so it is not an [`ObjectColliderGroup`].
#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveCollider {
    /// Form key of the reference, the key its colliders are removed and added back by.
    pub ref_key: String,
    pub translation: Vec3,
    pub rotation: Quat,
    pub half_extents: Vec3,
}

impl PrimitiveCollider {
    /// Whether every number the collider is built from is finite and the box has volume; parry
    /// builds a collider with a NaN pose into a NaN broad-phase centre (see [`Placement::is_finite`]).
    pub fn is_valid(&self) -> bool {
        self.translation.is_finite()
            && self.rotation.is_finite()
            && self.half_extents.is_finite()
            && self.half_extents.min_element() > 0.0
    }
}

#[derive(Default)]
pub struct CellColliderBatch {
    pub terrain: TerrainCollision,
    pub objects: Vec<ObjectColliderGroup>,
    /// Static boxes of placed primitives, built next to `objects` and removed with them.
    pub primitives: Vec<PrimitiveCollider>,
}

/// Parsed `.col.json`: just the shapes. The Havok `dynamic`/`mass` body metadata
/// that also lives in the sidecar is NOT read here — the engine takes those from
/// the collision manifest at cell assembly (see [`CollisionMeta`]); the sidecar is
/// read only lazily, for its geometry, on a cold bake. Cheap to clone (`Arc`-shared).
#[derive(Clone)]
pub struct SidecarData {
    pub shapes: Arc<Vec<PartShape>>,
    /// Shapes left out because their layer never touches the player.
    pub dropped_for_player: usize,
    /// The shapes on a trigger layer the player sets off (among the dropped ones): trigger
    /// volumes, never colliders.
    pub triggers: Arc<Vec<PartShape>>,
}

// The `.col.json` may also carry top-level `dynamic`/`mass`; serde ignores them
// here on purpose (the manifest is the single source of truth for those).
#[derive(serde::Deserialize)]
struct RawSidecar {
    shapes: Vec<RawShape>,
}

/// Mirror of the `.col.json` schema written by `fo4_collision_worker.py`: a
/// `type` tag plus optional fields per type.
#[derive(serde::Deserialize)]
pub(super) struct RawShape {
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) center: Option<[f32; 3]>,
    /// Quaternion as [x, y, z, w].
    pub(super) rotation: Option<[f32; 4]>,
    pub(super) radius: Option<f32>,
    pub(super) half_extents: Option<[f32; 3]>,
    pub(super) height: Option<f32>,
    pub(super) vertices: Option<Vec<[f32; 3]>>,
    /// Havok convex radius of a convex shape, engine units; absent in a sidecar written before
    /// the installer extracted it.
    pub(super) convex_radius: Option<f32>,
    pub(super) indices: Option<Vec<[u32; 3]>>,
    /// Name of the model node owning the shape (animated models only).
    pub(super) node: Option<String>,
    /// BGS material hash; absent or 0 = none.
    pub(super) material: Option<u32>,
    /// Havok filter layer (0-127); absent or unreadable = undecodable, kept solid.
    #[serde(default, deserialize_with = "lenient_layer")]
    pub(super) layer: ShapeLayer,
}

/// A shape's `layer` key as found in the sidecar.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShapeLayer {
    #[default]
    Absent,
    Valid(u8),
    /// Present but not an integer in 0..=255.
    Unreadable,
}

/// Reads `layer` without ever failing the sidecar: an odd value only makes that
/// shape's layer unreadable.
fn lenient_layer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ShapeLayer, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Null => ShapeLayer::Absent,
        other => other
            .as_u64()
            .and_then(|layer| u8::try_from(layer).ok())
            .map_or(ShapeLayer::Unreadable, ShapeLayer::Valid),
    })
}

/// The loose sidecar of a converted model: `foo.glb` -> `{asset_root}/foo.col.json`; `None` for a
/// path that is not a `.glb`.
pub fn sidecar_path(asset_root: &str, glb_path: &str) -> Option<String> {
    let stem = glb_path.strip_suffix(".glb")?;
    Some(format!("{asset_root}/{stem}.col.json"))
}

/// Read and parse a loose `.col.json` sidecar file. `None` = missing, unreadable,
/// or unparseable (caller spawns no collider). Read lazily — only on a cold
/// `cache/physics` miss, when the bake actually needs the geometry.
pub fn load_sidecar_file(
    col_json_path: &str,
    layers: &PlayerCollisionLayers,
) -> Option<SidecarData> {
    let bytes = std::fs::read(col_json_path).ok()?;
    parse_sidecar_bytes(&bytes, col_json_path, layers)
}

/// The manifest key for a runtime mesh path: lowercased and backslash-separated,
/// matching how the installer's worker builds keys ("meshes\\<rel>.glb" lowercased,
/// `/`->`\`). The runtime path starts with the `meshes\` root and may carry a `/`
/// from a MODL string (`model_path` is lowercased in the DB but not separator-
/// normalized), so both transforms are needed. A reposed model (`model_repose`) has its file's
/// metadata.
pub fn manifest_key(mesh_path: &str) -> String {
    file_of(mesh_path).replace('/', "\\").to_lowercase()
}

/// Load the collision metadata manifest the installer emits next to the loose
/// `.col.json` sidecars: a JSON object mapping each collision mesh key
/// (see [`manifest_key`]) to `[is_dynamic (0|1), mass (or null)]` or `[is_dynamic, mass, ragdoll (0|1)]`. The returned
/// map answers, per mesh, "does this have collision" (key present) and "is it
/// dynamic + mass", with no filesystem access — so cell assembly never opens a
/// sidecar. A missing or unparseable manifest is a whole-world collision loss.
pub fn load_manifest(
    path: &str,
) -> anyhow::Result<std::collections::HashMap<String, CollisionMeta>> {
    let bytes = std::fs::read(path).with_context(|| format!("manifest {path} unreadable"))?;
    let raw: std::collections::HashMap<String, ManifestRow> =
        serde_json::from_slice(&bytes).with_context(|| format!("manifest {path} unparseable"))?;
    Ok(raw
        .into_iter()
        .map(|(k, row)| (k, row.into_meta()))
        .collect())
}

/// One manifest row: `[dynamic, mass]`, `[dynamic, mass, ragdoll]` for meshes whose sidecar
/// carries ragdoll bodies, or `[dynamic, mass, ragdoll, water]` for dynamic meshes whose sidecar
/// carries water data (the ragdoll flag is then 0 or 1). Every shape is valid; anything else fails
/// the whole manifest parse.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum ManifestRow {
    Plain((u8, Option<f32>)),
    WithRagdoll((u8, Option<f32>, u8)),
    WithWater((u8, Option<f32>, u8, WaterBodyProps)),
}

impl ManifestRow {
    fn into_meta(self) -> CollisionMeta {
        match self {
            Self::Plain((dynamic, mass)) => CollisionMeta {
                dynamic: dynamic != 0,
                mass,
                ragdoll: false,
                water: None,
            },
            Self::WithRagdoll((dynamic, mass, ragdoll)) => CollisionMeta {
                dynamic: dynamic != 0,
                mass,
                ragdoll: ragdoll != 0,
                water: None,
            },
            Self::WithWater((dynamic, mass, ragdoll, water)) => CollisionMeta {
                dynamic: dynamic != 0,
                mass,
                ragdoll: ragdoll != 0,
                water: Some(Arc::new(water)),
            },
        }
    }
}

/// Parse a `.col.json` collision payload from its raw bytes. `label` is the mesh
/// path, used only for diagnostics. `None` means the payload was unparseable —
/// the caller spawns no collider. Malformed individual shapes are skipped with a
/// warning instead of failing the whole sidecar. Shapes on a layer that never
/// touches the player (per `layers`) are left out before baking; those on a trigger
/// layer the player sets off are kept apart as trigger volumes.
pub fn parse_sidecar_bytes(
    bytes: &[u8],
    label: &str,
    layers: &PlayerCollisionLayers,
) -> Option<SidecarData> {
    let raw: RawSidecar = match serde_json::from_slice(bytes) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("collision: unparseable sidecar {label}: {e}");
            return None;
        }
    };
    let PlayerSplit {
        solid,
        triggers,
        dropped,
    } = keep_player_solid(raw.shapes, layers, label);
    let total = solid.len() + triggers.len();
    let shapes = convert_part_shapes(solid);
    let triggers = convert_part_shapes(triggers);
    let converted = shapes.len() + triggers.len();
    if converted < total {
        tracing::warn!(
            "collision: {} of {} shapes malformed in {label}",
            total - converted,
            total
        );
    }
    Some(SidecarData {
        shapes: Arc::new(shapes),
        dropped_for_player: dropped,
        triggers: Arc::new(triggers),
    })
}

/// The well-formed ones of `raw`; a malformed shape is left out.
fn convert_part_shapes(raw: Vec<RawShape>) -> Vec<PartShape> {
    raw.into_iter()
        .filter_map(|raw| {
            let node = raw.node.clone();
            let material = raw.material.unwrap_or(0);
            convert_shape(raw).map(|shape| PartShape {
                shape,
                node,
                joint: None,
                material,
            })
        })
        .collect()
}

/// A sidecar's shapes by what they are to the player.
struct PlayerSplit {
    /// Shapes that can touch the player.
    solid: Vec<RawShape>,
    /// Left out of `solid`: shapes on a trigger layer the player sets off.
    triggers: Vec<RawShape>,
    /// How many shapes were left out of `solid`, `triggers` among them.
    dropped: usize,
}

/// The shapes that can touch the player, apart from the trigger shapes the player sets off.
fn keep_player_solid(
    shapes: Vec<RawShape>,
    layers: &PlayerCollisionLayers,
    label: &str,
) -> PlayerSplit {
    let total = shapes.len();
    let (kept, left_out): (Vec<RawShape>, Vec<RawShape>) =
        shapes.into_iter().partition(|shape| {
            let layer = match shape.layer {
                ShapeLayer::Absent => None,
                ShapeLayer::Valid(layer) => Some(layer),
                ShapeLayer::Unreadable => {
                    crate::utils::warn_once(&format!("collision-layer-unreadable:{label}"), || {
                        format!("collision: {label} has a shape whose layer is not an integer in 0..=255; it stays solid")
                    });
                    return true;
                }
            };
            match layers.solidity(layer) {
                LayerSolidity::Solid => true,
                LayerSolidity::NeverTouchesPlayer => false,
                LayerSolidity::SolidUnknown => {
                    if let Some(layer) = layer {
                        crate::utils::warn_once(&format!("collision-layer-unknown:{layer}"), || {
                            format!(
                                "collision: layer {layer} has no collision_layers row or no collides-with list; its shapes stay solid"
                            )
                        });
                    }
                    true
                }
            }
        });
    let dropped = total - kept.len();
    let triggers = left_out
        .into_iter()
        .filter(|shape| match shape.layer {
            ShapeLayer::Valid(layer) => layers.is_player_trigger(Some(layer)),
            ShapeLayer::Absent | ShapeLayer::Unreadable => false,
        })
        .collect();
    PlayerSplit {
        solid: kept,
        triggers,
        dropped,
    }
}

/// The installer's bound on a convex radius, in Havok metres (the largest radius in the game
/// data is 0.70).
const INSTALLER_MAX_CONVEX_RADIUS_METERS: f32 = 1.0;
/// The largest convex radius a sidecar may carry, in engine units. A larger value is corruption.
const MAX_CONVEX_RADIUS: f32 = INSTALLER_MAX_CONVEX_RADIUS_METERS * ENGINE_UNITS_PER_METER;
const CONVEX_RADIUS_MISSING: &str = "collision-convex-radius-missing";

/// The radius of a convex shape: a stored finite value in `0..=MAX_CONVEX_RADIUS` is used; a sidecar without
/// the key predates the radius extraction and gets 0 (one warning per run); anything else makes
/// the shape malformed (`None`).
fn resolve_convex_radius(stored: Option<f32>) -> Option<f32> {
    match stored {
        None => {
            crate::utils::warn_once(CONVEX_RADIUS_MISSING, || {
                "collision: a sidecar has convex shapes without \"convex_radius\" (written before the installer extracted it); their collision is the bare hull until `collision-only` regenerates the sidecars".to_owned()
            });
            Some(0.0)
        }
        Some(radius) if (0.0..=MAX_CONVEX_RADIUS).contains(&radius) => Some(radius),
        Some(_) => None,
    }
}

pub(super) fn convert_shape(s: RawShape) -> Option<ColShape> {
    let center = s.center.map_or(Vec3::ZERO, Vec3::from);
    let rotation = s.rotation.map_or(Quat::IDENTITY, |q| {
        Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
    });
    match s.kind.as_str() {
        // "aabb" is the C# converter's fallback-box type tag.
        "box" | "aabb" => Some(ColShape::Box {
            center,
            rotation,
            half_extents: Vec3::from(s.half_extents?),
        }),
        "sphere" => Some(ColShape::Sphere {
            center,
            radius: s.radius?,
        }),
        "capsule" => Some(ColShape::Capsule {
            center,
            rotation,
            radius: s.radius?,
            height: s.height?,
        }),
        "convex" => {
            let vertices = s.vertices?;
            if vertices.len() < 4 {
                return None;
            }
            Some(ColShape::Convex {
                center,
                rotation,
                vertices: vertices.into_iter().map(Vec3::from).collect(),
                radius: resolve_convex_radius(s.convex_radius)?,
            })
        }
        "trimesh" => {
            let vertices = s.vertices?;
            let indices = s.indices?;
            let n = vertices.len() as u32;
            if vertices.is_empty() || indices.is_empty() {
                return None;
            }
            if indices.iter().any(|tri| tri.iter().any(|&i| i >= n)) {
                return None;
            }
            Some(ColShape::Trimesh {
                vertices: vertices.into_iter().map(Vec3::from).collect(),
                indices,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    //! Sidecar JSON follows the shape table of the collision sidecar format.

    use serde_json::{Value, json};

    use super::*;
    use crate::assets::db::collision_layers::CollisionLayerRow;

    fn all_solid() -> PlayerCollisionLayers {
        PlayerCollisionLayers::all_solid()
    }

    fn layer_row(
        form_key: &str,
        editor_id: &str,
        index: i64,
        flags: i64,
        collides_with: Option<&[&str]>,
    ) -> CollisionLayerRow {
        CollisionLayerRow {
            form_key: form_key.to_owned(),
            editor_id: Some(editor_id.to_owned()),
            layer_index: Some(index),
            flags: Some(flags),
            collides_with: collides_with.map(|keys| keys.iter().map(|k| (*k).to_owned()).collect()),
        }
    }

    /// Layer 1 solid (lists the controller), 12 trigger, 15 never touches the player.
    fn sample_layers() -> PlayerCollisionLayers {
        PlayerCollisionLayers::from_rows(&[
            layer_row("A:x.esm", "L_CHARCONTROLLER", 30, 0, Some(&["B:x.esm"])),
            layer_row("B:x.esm", "L_CHARBUMPER", 56, 0, Some(&["A:x.esm"])),
            layer_row("C:x.esm", "L_STATIC", 1, 0, Some(&["A:x.esm"])),
            layer_row("D:x.esm", "L_TRIGGER", 12, 3, Some(&["A:x.esm"])),
            layer_row("E:x.esm", "L_NONCOLLIDABLE", 15, 0, Some(&["C:x.esm"])),
        ])
        .unwrap()
    }

    #[test]
    fn a_cell_that_lost_its_objects_keeps_terrain_but_a_landless_one_has_no_ground() {
        let terrain = || TerrainCollision::Present(TerrainColliderSpec::flat(0.0));
        assert!(matches!(
            terrain().without_objects(),
            TerrainCollision::Present(_)
        ));
        assert!(matches!(
            TerrainCollision::Absent.without_objects(),
            TerrainCollision::Failed
        ));
        assert!(matches!(
            TerrainCollision::Failed.without_objects(),
            TerrainCollision::Failed
        ));
    }

    #[test]
    fn a_flat_terrain_spec_covers_a_whole_cell_and_is_valid() {
        let spec = TerrainColliderSpec::flat(3.5);
        assert_eq!(spec.heights.len(), TERRAIN_SAMPLE_COUNT);
        assert!(spec.heights.iter().all(|&height| height == 3.5));
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn a_terrain_spec_with_the_wrong_sample_count_is_rejected() {
        for len in [0, TERRAIN_SAMPLE_COUNT - 1, TERRAIN_SAMPLE_COUNT + 1] {
            let spec = TerrainColliderSpec {
                heights: vec![0.0; len].into(),
            };
            assert!(
                matches!(spec.validate(), Err(TerrainSpecError::SampleCount { len: found }) if found == len),
                "len {len}"
            );
        }
    }

    #[test]
    fn a_terrain_spec_with_a_non_finite_height_is_rejected_with_its_index() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut heights = vec![0.0; TERRAIN_SAMPLE_COUNT];
            heights[17] = bad;
            let spec = TerrainColliderSpec {
                heights: heights.into(),
            };
            assert!(
                matches!(
                    spec.validate(),
                    Err(TerrainSpecError::NonFiniteHeight { index: 17, .. })
                ),
                "{bad}"
            );
        }
    }

    fn convert(shape: Value) -> Option<ColShape> {
        convert_shape(serde_json::from_value(shape).unwrap())
    }

    fn tetrahedron() -> Value {
        json!([
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0]
        ])
    }

    #[test]
    fn box_shape_defaults_to_the_origin_and_identity_rotation() {
        let shape = convert(json!({ "type": "box", "half_extents": [1.0, 2.0, 3.0] })).unwrap();
        assert!(matches!(
            shape,
            ColShape::Box { center, rotation, half_extents }
                if center == Vec3::ZERO && rotation == Quat::IDENTITY && half_extents == Vec3::new(1.0, 2.0, 3.0)
        ));
    }

    #[test]
    fn aabb_is_an_alias_for_box() {
        let shape = convert(json!({ "type": "aabb", "half_extents": [1.0, 1.0, 1.0] }));
        assert!(matches!(shape, Some(ColShape::Box { .. })));
    }

    #[test]
    fn rotations_are_normalised() {
        let shape = convert(json!({
            "type": "capsule", "radius": 1.0, "height": 4.0, "rotation": [0.0, 0.0, 0.0, 4.0]
        }))
        .unwrap();
        assert!(matches!(shape, ColShape::Capsule { rotation, .. } if rotation == Quat::IDENTITY));
    }

    #[test]
    fn shapes_missing_a_required_field_are_dropped() {
        let incomplete = [
            json!({ "type": "box" }),
            json!({ "type": "sphere" }),
            json!({ "type": "capsule", "radius": 1.0 }),
            json!({ "type": "capsule", "height": 2.0 }),
            json!({ "type": "convex" }),
            json!({ "type": "trimesh", "vertices": [[0.0, 0.0, 0.0]] }),
            json!({ "type": "trimesh", "indices": [[0, 0, 0]] }),
            json!({ "type": "cone", "radius": 1.0 }),
        ];
        for shape in incomplete {
            assert!(convert(shape.clone()).is_none(), "{shape}");
        }
    }

    #[test]
    fn convex_needs_at_least_four_points() {
        let three = json!({
            "type": "convex",
            "vertices": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "convex_radius": 0.0,
        });
        assert!(convert(three).is_none());
        let four = json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.0 });
        assert!(
            matches!(convert(four), Some(ColShape::Convex { vertices, .. }) if vertices.len() == 4)
        );
    }

    fn convex_radius_of(shape: Value) -> Option<f32> {
        match convert(shape)? {
            ColShape::Convex { radius, .. } => Some(radius),
            other => panic!("not a convex shape: {other:?}"),
        }
    }

    #[test]
    fn a_convex_shape_carries_the_stored_radius() {
        let shape = json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.07 });
        assert_eq!(convex_radius_of(shape), Some(0.07));
    }

    #[test]
    fn a_stored_radius_of_zero_is_a_bare_hull() {
        let shape = json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.0 });
        assert_eq!(convex_radius_of(shape), Some(0.0));
    }

    #[test]
    fn a_convex_shape_without_the_key_keeps_its_hull_with_radius_zero_and_warns_once() {
        crate::utils::forget_once(CONVEX_RADIUS_MISSING);
        let log = crate::audio::test_support::SharedBuffer::default();
        let guard = log.capture("warn");
        let shape = || json!({ "type": "convex", "vertices": tetrahedron() });
        let radii = [convex_radius_of(shape()), convex_radius_of(shape())];
        drop(guard);
        assert_eq!(radii, [Some(0.0), Some(0.0)]);
        let warnings = log.drain();
        assert_eq!(warnings.lines().count(), 1, "{warnings}");
    }

    #[test]
    fn a_stored_radius_does_not_warn() {
        crate::utils::forget_once(CONVEX_RADIUS_MISSING);
        let log = crate::audio::test_support::SharedBuffer::default();
        let guard = log.capture("warn");
        let shape = json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.0 });
        convex_radius_of(shape);
        drop(guard);
        assert_eq!(log.drain(), "");
    }

    #[test]
    fn a_negative_radius_makes_the_convex_shape_malformed() {
        let negative =
            json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": -0.01 });
        assert_eq!(convex_radius_of(negative), None);
    }

    #[test]
    fn a_non_finite_radius_is_malformed() {
        let just_above_the_bound = MAX_CONVEX_RADIUS.next_up();
        for radius in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -f32::MIN_POSITIVE,
            just_above_the_bound,
            1.0e6,
        ] {
            assert_eq!(resolve_convex_radius(Some(radius)), None, "{radius}");
        }
        assert_eq!(resolve_convex_radius(Some(0.0)), Some(0.0));
        assert_eq!(
            resolve_convex_radius(Some(MAX_CONVEX_RADIUS)),
            Some(MAX_CONVEX_RADIUS)
        );
    }

    #[test]
    fn the_radius_bound_is_the_installers_one_havok_metre_in_engine_units() {
        let radius_of = |radius: f32| {
            convex_radius_of(
                json!({ "type": "convex", "vertices": tetrahedron(), "convex_radius": radius }),
            )
        };
        assert_eq!(radius_of(6.99), Some(6.99));
        assert_eq!(radius_of(7.01), None);
    }

    #[test]
    fn a_sidecar_drops_only_the_convex_shape_with_a_malformed_radius() {
        let sidecar = json!({
            "shapes": [
                { "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.07, "node": "good" },
                { "type": "convex", "vertices": tetrahedron(), "convex_radius": -1.0, "node": "bad" },
                { "type": "convex", "vertices": tetrahedron(), "convex_radius": 7.5, "node": "too big" },
                { "type": "convex", "vertices": tetrahedron(), "convex_radius": 0.0, "node": "bare" },
            ],
        });
        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();
        let nodes: Vec<_> = parsed.shapes.iter().map(|s| s.node.as_deref()).collect();
        assert_eq!(nodes, [Some("good"), Some("bare")]);
    }

    #[test]
    fn trimesh_rejects_empty_geometry_and_out_of_range_indices() {
        let triangle = json!([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        let cases = [
            json!({ "type": "trimesh", "vertices": [], "indices": [[0, 1, 2]] }),
            json!({ "type": "trimesh", "vertices": triangle, "indices": [] }),
            json!({ "type": "trimesh", "vertices": triangle, "indices": [[0, 1, 3]] }),
        ];
        for case in cases {
            assert!(convert(case.clone()).is_none(), "{case}");
        }
        let valid = json!({ "type": "trimesh", "vertices": triangle, "indices": [[0, 1, 2]] });
        assert!(
            matches!(convert(valid), Some(ColShape::Trimesh { indices, .. }) if indices == [[0, 1, 2]])
        );
    }

    #[test]
    fn parse_keeps_valid_shapes_and_skips_malformed_ones() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "center": [1.0, 2.0, 3.0], "radius": 0.5, "node": "Door" },
                { "type": "sphere" },
            ],
        });
        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();
        assert_eq!(parsed.shapes.len(), 1);
        assert_eq!(parsed.shapes[0].node.as_deref(), Some("Door"));
        assert_eq!(parsed.shapes[0].joint, None);
    }

    #[test]
    fn parse_keeps_only_shapes_that_can_touch_the_player() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "radius": 1.0, "layer": 1, "node": "wall" },
                { "type": "sphere", "radius": 1.0, "layer": 12 },
                { "type": "sphere", "radius": 1.0, "layer": 15 },
                { "type": "sphere", "radius": 1.0, "layer": 99, "node": "unknown row" },
                { "type": "sphere", "radius": 1.0, "node": "no layer" },
            ],
        });
        let parsed = parse_sidecar_bytes(
            &serde_json::to_vec(&sidecar).unwrap(),
            "test",
            &sample_layers(),
        )
        .unwrap();
        let nodes: Vec<_> = parsed.shapes.iter().map(|s| s.node.as_deref()).collect();
        assert_eq!(nodes, [Some("wall"), Some("unknown row"), Some("no layer")]);
        assert_eq!(parsed.dropped_for_player, 2);
    }

    #[test]
    fn a_shape_on_a_trigger_layer_the_player_sets_off_is_a_trigger_and_no_collider() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "radius": 1.0, "layer": 1, "node": "peg" },
                { "type": "sphere", "radius": 1.0, "layer": 12, "node": "wire" },
                { "type": "sphere", "layer": 12, "node": "malformed wire" },
                { "type": "sphere", "radius": 1.0, "layer": 15, "node": "noncollidable" },
            ],
        });

        let parsed = parse_sidecar_bytes(
            &serde_json::to_vec(&sidecar).unwrap(),
            "test",
            &sample_layers(),
        )
        .unwrap();

        let nodes = |shapes: &[PartShape]| -> Vec<String> {
            shapes.iter().filter_map(|s| s.node.clone()).collect()
        };
        assert_eq!(nodes(&parsed.shapes), ["peg"]);
        assert_eq!(nodes(&parsed.triggers), ["wire"]);
        assert_eq!(parsed.dropped_for_player, 3);
    }

    #[test]
    fn without_layer_knowledge_no_shape_is_a_trigger() {
        let sidecar = json!({ "shapes": [{ "type": "sphere", "radius": 1.0, "layer": 12 }] });

        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();

        assert_eq!(parsed.shapes.len(), 1);
        assert!(parsed.triggers.is_empty());
    }

    #[test]
    fn an_unreadable_layer_keeps_that_shape_solid_without_failing_the_sidecar() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "radius": 1.0, "layer": 300, "node": "too big" },
                { "type": "sphere", "radius": 1.0, "layer": -1, "node": "negative" },
                { "type": "sphere", "radius": 1.0, "layer": "x", "node": "text" },
                { "type": "sphere", "radius": 1.0, "layer": 1.5, "node": "fraction" },
                { "type": "sphere", "radius": 1.0, "layer": null, "node": "null" },
                { "type": "sphere", "radius": 1.0, "layer": 15, "node": "dropped" },
            ],
        });
        let parsed = parse_sidecar_bytes(
            &serde_json::to_vec(&sidecar).unwrap(),
            "test",
            &sample_layers(),
        )
        .unwrap();
        let nodes: Vec<_> = parsed
            .shapes
            .iter()
            .map(|s| s.node.as_deref().unwrap())
            .collect();
        assert_eq!(nodes, ["too big", "negative", "text", "fraction", "null"]);
        assert_eq!(parsed.dropped_for_player, 1);
    }

    #[test]
    fn a_sidecar_whose_shapes_all_miss_the_player_parses_to_no_shapes() {
        let sidecar =
            json!({ "shapes": [{ "type": "box", "half_extents": [1.0, 1.0, 1.0], "layer": 12 }] });
        let parsed = parse_sidecar_bytes(
            &serde_json::to_vec(&sidecar).unwrap(),
            "test",
            &sample_layers(),
        )
        .unwrap();
        assert!(parsed.shapes.is_empty());
        assert_eq!(parsed.dropped_for_player, 1);
    }

    #[test]
    fn dropped_shapes_are_not_counted_as_malformed_and_malformed_ones_still_are() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "radius": 1.0, "layer": 1 },
                { "type": "sphere", "layer": 1 },
                { "type": "sphere", "layer": 15 },
            ],
        });
        let parsed = parse_sidecar_bytes(
            &serde_json::to_vec(&sidecar).unwrap(),
            "test",
            &sample_layers(),
        )
        .unwrap();
        assert_eq!(parsed.shapes.len(), 1);
        assert_eq!(parsed.dropped_for_player, 1);
    }

    #[test]
    fn without_layer_knowledge_nothing_is_dropped() {
        let sidecar = json!({ "shapes": [{ "type": "sphere", "radius": 1.0, "layer": 15 }] });
        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();
        assert_eq!(parsed.shapes.len(), 1);
        assert_eq!(parsed.dropped_for_player, 0);
    }

    #[test]
    fn parse_reads_the_material_and_defaults_to_none() {
        let sidecar = json!({
            "shapes": [
                { "type": "sphere", "radius": 0.5, "material": 2_052_480_620_u32 },
                { "type": "sphere", "radius": 0.5 },
            ],
        });
        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();
        assert_eq!(parsed.shapes[0].material, 2_052_480_620);
        assert_eq!(parsed.shapes[1].material, 0);
    }

    #[test]
    fn parse_ignores_the_dynamic_and_mass_keys() {
        let sidecar = json!({ "shapes": [], "dynamic": true, "mass": 12.5 });
        let parsed =
            parse_sidecar_bytes(&serde_json::to_vec(&sidecar).unwrap(), "test", &all_solid())
                .unwrap();
        assert!(parsed.shapes.is_empty());
    }

    #[test]
    fn parse_rejects_unparseable_payloads() {
        assert!(parse_sidecar_bytes(b"{ nope", "test", &all_solid()).is_none());
        assert!(
            parse_sidecar_bytes(b"{}", "test", &all_solid()).is_none(),
            "no shapes key"
        );
    }

    #[test]
    fn load_sidecar_file_reads_from_disk_and_returns_none_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.col.json");
        std::fs::write(&path, br#"{"shapes":[{"type":"sphere","radius":1.0}]}"#).unwrap();
        assert_eq!(
            load_sidecar_file(path.to_str().unwrap(), &all_solid())
                .unwrap()
                .shapes
                .len(),
            1
        );
        assert!(
            load_sidecar_file(
                dir.path().join("b.col.json").to_str().unwrap(),
                &all_solid()
            )
            .is_none()
        );
    }

    #[test]
    fn a_reposed_model_has_the_manifest_key_of_its_file() {
        let reposed = crate::assets::types::model_repose::variant_path(
            "meshes/Weapons/Gun.glb",
            &[crate::assets::types::model_repose::NodeRepose {
                node: "CSight".to_owned(),
                delta: glam::Mat4::from_translation(Vec3::X),
            }],
        );
        assert_eq!(
            manifest_key(&reposed),
            manifest_key("meshes/Weapons/Gun.glb")
        );
    }

    #[test]
    fn manifest_key_lowercases_and_uses_backslashes() {
        assert_eq!(
            manifest_key("meshes/Architecture/Walls/Wall01.glb"),
            "meshes\\architecture\\walls\\wall01.glb"
        );
        assert_eq!(manifest_key("meshes\\a.glb"), "meshes\\a.glb");
    }

    fn manifest_file(contents: &str) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("collision_manifest.json");
        std::fs::write(&path, contents).unwrap();
        let path = path.to_str().unwrap().to_owned();
        (dir, path)
    }

    #[test]
    fn manifest_rows_decode_dynamic_mass_and_ragdoll_flags() {
        let (_dir, path) = manifest_file(
            r#"{"meshes\\wall.glb":[0,null],"meshes\\bottle.glb":[1,0.5],"meshes\\skeleton.glb":[1,10.0,1],"meshes\\chain.glb":[1,2.0,0]}"#,
        );
        let manifest = load_manifest(&path).unwrap();
        assert_eq!(manifest.len(), 4);
        let wall = &manifest["meshes\\wall.glb"];
        assert!(!wall.dynamic && wall.mass.is_none() && !wall.ragdoll && wall.water.is_none());
        let bottle = &manifest["meshes\\bottle.glb"];
        assert!(bottle.dynamic && bottle.mass == Some(0.5) && !bottle.ragdoll);
        assert!(manifest["meshes\\skeleton.glb"].ragdoll);
        assert!(!manifest["meshes\\chain.glb"].ragdoll);
    }

    #[test]
    fn a_four_element_row_carries_the_water_object_of_a_dynamic_body() {
        let (_dir, path) = manifest_file(
            r#"{"meshes\\crate.glb":[1,3.5,0,{"layer":4,"part":0,"materials":[[2086,1],[7,2]]}],"meshes\\doll.glb":[1,2.0,1,{"layer":10,"part":0,"materials":[[7,1]]}]}"#,
        );
        let manifest = load_manifest(&path).unwrap();
        let crate_meta = &manifest["meshes\\crate.glb"];
        let water = crate_meta.water.as_ref().unwrap();
        assert_eq!((water.layer, water.part), (4, 0));
        assert_eq!(water.materials, [(2086, 1), (7, 2)]);
        assert!(!crate_meta.ragdoll);
        let doll = &manifest["meshes\\doll.glb"];
        assert!(doll.ragdoll && doll.water.is_some());
    }

    #[test]
    fn a_water_object_that_is_not_a_body_description_fails_the_whole_manifest() {
        let (_dir, path) = manifest_file(r#"{"a":[1,2.0,0,{"layer":"x"}]}"#);
        assert!(load_manifest(&path).is_err());
    }

    #[test]
    fn an_unparseable_or_missing_manifest_is_an_error() {
        let (dir, truncated) = manifest_file(r#"{"meshes\\wall.glb":[0,nu"#);
        assert!(load_manifest(&truncated).is_err());
        let missing = dir.path().join("absent.json");
        assert!(load_manifest(missing.to_str().unwrap()).is_err());
    }

    #[test]
    fn a_row_of_the_wrong_arity_fails_the_whole_manifest() {
        let (_dir, path) = manifest_file(r#"{"a":[1,2.0],"b":[1]}"#);
        assert!(load_manifest(&path).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_sidecar_bytes_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..300)) {
            let _ = parse_sidecar_bytes(&bytes, "fuzz", &all_solid());
        }

        #[test]
        fn arbitrary_trimesh_indices_never_panic_the_converter(
            indices in proptest::collection::vec(proptest::prelude::any::<[u32; 3]>(), 0..8),
            vertex_count in 0_usize..6,
        ) {
            let vertices: Vec<[f32; 3]> = (0..vertex_count).map(|i| [i as f32, 0.0, 0.0]).collect();
            let shape = json!({ "type": "trimesh", "vertices": vertices, "indices": indices });
            let converted = convert(shape);
            if let Some(ColShape::Trimesh { vertices, indices }) = converted {
                proptest::prop_assert!(indices.iter().flatten().all(|&i| (i as usize) < vertices.len()));
            }
        }
    }

    mod primitive_collider_validity {
        use super::*;

        fn box_at_rest() -> PrimitiveCollider {
            PrimitiveCollider {
                ref_key: "0A7001:Fallout4.esm".to_owned(),
                translation: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.5),
                half_extents: Vec3::new(4.0, 2.0, 3.0),
            }
        }

        #[test]
        fn a_finite_box_with_volume_is_valid() {
            assert!(box_at_rest().is_valid());
        }

        #[test]
        fn a_non_finite_translation_is_invalid() {
            let collider = PrimitiveCollider {
                translation: Vec3::new(1.0, f32::NAN, 3.0),
                ..box_at_rest()
            };

            assert!(!collider.is_valid());
        }

        #[test]
        fn a_non_finite_rotation_is_invalid() {
            let collider = PrimitiveCollider {
                rotation: Quat::from_xyzw(0.0, f32::NAN, 0.0, 1.0),
                ..box_at_rest()
            };

            assert!(!collider.is_valid());
        }

        #[test]
        fn a_non_finite_half_extent_is_invalid_whichever_axis_holds_it() {
            for axis in 0..3 {
                for bad in [f32::NAN, f32::INFINITY] {
                    let mut half_extents = Vec3::new(4.0, 2.0, 3.0);
                    half_extents[axis] = bad;
                    let collider = PrimitiveCollider {
                        half_extents,
                        ..box_at_rest()
                    };

                    assert!(!collider.is_valid(), "axis {axis}, {bad}");
                }
            }
        }

        #[test]
        fn a_box_with_no_extent_on_any_axis_is_invalid() {
            for axis in 0..3 {
                let mut half_extents = Vec3::new(4.0, 2.0, 3.0);
                half_extents[axis] = 0.0;
                let collider = PrimitiveCollider {
                    half_extents,
                    ..box_at_rest()
                };

                assert!(!collider.is_valid(), "axis {axis}");
            }
        }
    }
}
