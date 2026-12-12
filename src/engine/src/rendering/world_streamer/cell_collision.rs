//! The collision half of full-detail cell assembly: which placed meshes collide, and as which
//! kind of body. Shared by cell loads and the offline physics cache bake, so both key their
//! collider blobs alike.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::Mat4;
use tracing::info_span;

use super::world_edits::{GroupBody, group_body};
use super::{BaseObjectInfo, WorkerShared, ragdoll_sidecar_path};
use crate::assets::db::placed_objects::PlacedObject;
use crate::sim::collision::{ObjectColliderGroup, Placement, manifest_key};

/// How a reference drawn as a single mesh collides in a full-detail cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RefCollision<'o> {
    Plain,
    /// A pick-upable item, by the reference's form key.
    Item(&'o str),
}

/// `None` for a toggleable marker, which collides exactly as much as it renders: not at all.
pub(super) fn mesh_ref_collision<'o>(
    obj: &'o PlacedObject,
    is_marker: bool,
    info: &BaseObjectInfo,
) -> Option<RefCollision<'o>> {
    if is_marker {
        return None;
    }
    Some(
        obj.form_key
            .as_deref()
            .filter(|_| info.pickable)
            .map_or(RefCollision::Plain, RefCollision::Item),
    )
}

/// The collision placements of one cell's references, by mesh path.
#[derive(Default)]
pub(super) struct CollisionPlacements {
    /// Placements of references that are not items, weapon parts included.
    pub(super) plain: HashMap<String, Vec<Placement>>,
    /// Placements of pick-upable item references, kept apart: a static-only item mesh becomes a
    /// pinned body, never the plain references sharing its path.
    items: HashMap<String, Vec<Placement>>,
}

impl CollisionPlacements {
    /// Adds the placement of `obj` drawn as `mesh_path` at `transform`, the matrix the renderer
    /// uses.
    pub(super) fn add_ref(
        &mut self,
        obj: &PlacedObject,
        mesh_path: &str,
        transform: Mat4,
        role: RefCollision<'_>,
    ) {
        // Rapier poses carry no scale, so it travels separately and is baked into the shape data
        // at collider build time.
        let (_, rotation, translation) = transform.to_scale_rotation_translation();
        let placement = Placement {
            translation,
            rotation,
            scale: obj.scale as f32,
            ref_key: obj.form_key.clone(),
            ragdoll_pose: obj.ragdoll_pose.as_deref().map(Arc::from),
            part_local: None,
        };
        let paths = match role {
            RefCollision::Plain => &mut self.plain,
            RefCollision::Item(_) => &mut self.items,
        };
        paths
            .entry(mesh_path.to_owned())
            .or_default()
            .push(placement);
    }

    /// The collider groups of the meshes that collide. A manifest entry exists iff the mesh has a
    /// `.col.json` (the installer indexes only meshes with collision), so this decides from memory
    /// alone; the shapes load lazily at bake time, only on a cold `.colbin` miss. No sidecar means
    /// the vanilla NIF has no Havok collision (wires, vines, decals, FX) and the mesh is
    /// walk-through: a render-AABB fallback box here turns ~28% of Commonwealth placements into
    /// invisible walls. `dropped` marks a dropped object, which is always a moving body.
    pub(super) fn into_groups(self, shared: &WorkerShared, dropped: bool) -> CollisionGroups {
        let mut groups = CollisionGroups::default();
        if self.plain.is_empty() && self.items.is_empty() {
            return groups;
        }
        let _span = info_span!(
            "load_collision",
            paths = self.plain.len() + self.items.len()
        )
        .entered();
        let placements = (self
            .plain
            .into_iter()
            .map(|(path, placements)| (path, placements, false)))
        .chain(
            self.items
                .into_iter()
                .map(|(path, placements)| (path, placements, true)),
        );
        for (path, placements, items) in placements {
            let Some(meta) = shared.collision_manifest.get(&manifest_key(&path)) else {
                continue;
            };
            let GroupBody { dynamic, pinned } = group_body(items, meta.dynamic, dropped);
            if dynamic {
                groups.dynamic_paths.insert(path.clone());
            }
            if pinned {
                groups.pinned_paths.insert(path.clone());
            }
            if items {
                groups.item_paths.insert(path.clone());
            }
            if meta.ragdoll {
                groups.ragdoll_paths.insert(path.clone());
            }
            let ragdoll_sidecar = meta
                .ragdoll
                .then(|| ragdoll_sidecar_path(&shared.asset_root, &path))
                .flatten();
            groups.objects.push(ObjectColliderGroup {
                path,
                placements,
                dynamic,
                mass: meta.mass,
                ragdoll_sidecar,
                water: meta.water.clone(),
                pinned,
            });
        }
        groups
    }
}

/// The collider groups of a cell, with the mesh paths the render half treats specially.
#[derive(Default)]
pub(super) struct CollisionGroups {
    pub(super) objects: Vec<ObjectColliderGroup>,
    /// Havok-dynamic meshes: their render instances become per-frame-updated rigid bodies.
    pub(super) dynamic_paths: HashSet<String>,
    /// Static-only item meshes: their item placements are pinned bodies, whose rows track entities
    /// like dynamic ones so a taken item can be hidden.
    pub(super) pinned_paths: HashSet<String>,
    /// Item meshes that collide: only their references hold a body and are items.
    pub(super) item_paths: HashSet<String>,
    /// Meshes whose sidecar describes a ragdoll: their placements track entities (row hiding,
    /// skinned replacement) like animated objects.
    pub(super) ragdoll_paths: HashSet<String>,
}
