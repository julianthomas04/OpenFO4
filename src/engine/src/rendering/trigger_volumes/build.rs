//! Builds the world-space trigger volumes of placed references from the data the install has, on
//! the cell worker.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use glam::Vec3;
use rapier3d::prelude::{Pose, SharedShape};

use super::{TriggerVolume, VolumeSource};
use crate::assets::db::DbClient;
use crate::assets::db::collision_layers::PlayerCollisionLayers;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::db::placed_primitives::{PlacedPrimitive, PrimitiveRole, PrimitiveShape};
use crate::assets::types::glb_key::glb_key;
use crate::bethesda_space::{UNITS_TO_ENGINE, position_to_engine, rotation_to_engine};
use crate::papyrus::LOG_TARGET;
use crate::sim::bake::merge_shapes_of_material;
use crate::sim::collision::{ColShape, load_sidecar_file, sidecar_path};

/// The trigger volumes of placed references: their primitive, and the shapes of their model on a
/// trigger layer the player sets off (which layers those are comes from the layer table). A
/// model's trigger shapes are read from its sidecar once per session.
pub(crate) struct TriggerShapes {
    asset_root: String,
    layers: PlayerCollisionLayers,
    /// Trigger shapes in model space by model path; empty for a model without any.
    by_model: Mutex<HashMap<String, Arc<Vec<ColShape>>>>,
}

impl TriggerShapes {
    pub(crate) fn new(asset_root: &Path, layers: PlayerCollisionLayers) -> Self {
        Self {
            asset_root: asset_root.to_string_lossy().into_owned(),
            layers,
            by_model: Mutex::default(),
        }
    }

    /// The volumes of `refs`, each at its reference's position, rotation and scale. A failed read
    /// is logged and leaves that source out; the rest still count.
    pub(crate) fn volumes(&self, db: &DbClient, refs: &[&PlacedObject]) -> Vec<TriggerVolume> {
        let keys: Vec<&str> = refs
            .iter()
            .filter_map(|obj| obj.form_key.as_deref())
            .collect();
        if keys.is_empty() {
            return Vec::new();
        }
        let primitives = self.primitives(db, &keys);
        let models = models(db, refs);
        let mut volumes = Vec::new();
        for obj in refs {
            let Some(key) = obj.form_key.as_deref() else {
                continue;
            };
            let Some(placement) = Placement::of(obj) else {
                crate::utils::warn_once(&format!("trigger-placement:{key}"), || {
                    format!(
                        "{key} has a non-finite position or rotation, or a scale that is not positive; it gets no trigger volume"
                    )
                });
                continue;
            };
            if let Some(primitive) = primitives.get(key) {
                volumes.extend(primitive_volume(
                    key,
                    obj.base_object.as_deref(),
                    primitive,
                    &placement,
                ));
            }
            if let Some(model) = obj.base_object.as_deref().and_then(|base| models.get(base)) {
                volumes.extend(self.model_volumes(key, &glb_key(model), &placement));
            }
        }
        volumes
    }

    fn primitives(&self, db: &DbClient, keys: &[&str]) -> HashMap<String, PlacedPrimitive> {
        if !self.layers.player_sets_off_primitives() {
            return HashMap::new();
        }
        db.get_placed_primitives(keys).unwrap_or_else(|error| {
            crate::utils::warn_once("trigger-primitives-unreadable", || {
                format!("the placed primitives cannot be read ({error:#}); no primitive is a trigger volume")
            });
            HashMap::new()
        })
    }

    fn model_volumes(&self, key: &str, path: &str, placement: &Placement) -> Vec<TriggerVolume> {
        let shapes = self.model_triggers(path);
        merge_shapes_of_material(shapes.iter(), 0, placement.scale, path)
            .into_iter()
            .map(|cached| {
                TriggerVolume::new(
                    key.to_owned(),
                    VolumeSource::Sidecar,
                    placement.pose * cached.local_pose,
                    cached.shape,
                )
            })
            .collect()
    }

    /// The trigger shapes of the model at `path`, at its rest pose: a shape bound to an animated
    /// node stays where the model was authored.
    fn model_triggers(&self, path: &str) -> Arc<Vec<ColShape>> {
        if let Some(shapes) = self.cache().get(path) {
            return Arc::clone(shapes);
        }
        // Read outside the lock: another cell worker may read the same sidecar meanwhile, and
        // the first one stored wins.
        let shapes: Vec<ColShape> = sidecar_path(&self.asset_root, path)
            .and_then(|sidecar| load_sidecar_file(&sidecar, &self.layers))
            .map_or_else(Vec::new, |data| {
                data.triggers
                    .iter()
                    .map(|part| part.shape.clone())
                    .collect()
            });
        Arc::clone(
            self.cache()
                .entry(path.to_owned())
                .or_insert_with(|| Arc::new(shapes)),
        )
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Vec<ColShape>>>> {
        self.by_model
            .lock()
            .expect("the trigger shape cache lock is never poisoned")
    }
}

fn models(db: &DbClient, refs: &[&PlacedObject]) -> HashMap<String, String> {
    let mut bases: Vec<&str> = refs
        .iter()
        .filter_map(|obj| obj.base_object.as_deref())
        .collect();
    bases.sort_unstable();
    bases.dedup();
    db.get_base_model_paths(&bases).unwrap_or_else(|error| {
        tracing::error!(target: LOG_TARGET, "the models of scripted references cannot be read ({error:#}); their models give no trigger volume");
        HashMap::new()
    })
}

/// Where a reference stands in engine space.
struct Placement {
    pose: Pose,
    scale: f32,
}

impl Placement {
    fn of(obj: &PlacedObject) -> Option<Self> {
        let translation = position_to_engine(
            obj.position_x as f32,
            obj.position_y as f32,
            obj.position_z as f32,
        );
        let rotation = rotation_to_engine(
            obj.rotation_x as f32,
            obj.rotation_y as f32,
            obj.rotation_z as f32,
        );
        let scale = obj.scale as f32;
        (translation.is_finite() && rotation.is_finite() && scale.is_finite() && scale > 0.0).then(
            || Self {
                pose: Pose::from_parts(translation, rotation),
                scale,
            },
        )
    }
}

/// The primitive's volume, centred on its reference. Only a trigger candidate (see
/// [`PrimitiveRole`]) is a volume: a collision marker's box collides instead, and the types other
/// than boxes and spheres (planes, lines, ellipsoids) mark no trigger of a scripted reference in
/// the game's data and give none. The caller passes scripted references only.
fn primitive_volume(
    key: &str,
    base: Option<&str>,
    primitive: &PlacedPrimitive,
    placement: &Placement,
) -> Option<TriggerVolume> {
    let [x, y, z] = primitive.half_extents;
    if !primitive
        .half_extents
        .iter()
        .all(|extent| extent.is_finite() && *extent > 0.0)
    {
        crate::utils::warn_once(&format!("trigger-primitive-degenerate:{key}"), || {
            format!(
                "{key} has a primitive with half-extents {:?}; it is no trigger volume",
                primitive.half_extents
            )
        });
        return None;
    }
    let size = UNITS_TO_ENGINE * placement.scale;
    // The half-extents are the stored bounds halved (see `STORED_BOUNDS_PER_HALF_EXTENT`): half the edge of a
    // box, the radius of a sphere (its three stored values are the diameter).
    let role = PrimitiveRole::of(base, primitive.shape);
    let shape = match (role, primitive.shape) {
        (PrimitiveRole::TriggerCandidate, PrimitiveShape::Box) => {
            let half = Vec3::new(x, z, y) * size;
            SharedShape::cuboid(half.x, half.y, half.z)
        }
        (PrimitiveRole::TriggerCandidate, PrimitiveShape::Sphere) => SharedShape::ball(x * size),
        (role, shape) => {
            crate::utils::debug_once(&format!("trigger-primitive:{role:?}:{shape:?}"), || {
                format!("{key} has a {shape:?} primitive of role {role:?}; it is no trigger volume")
            });
            return None;
        }
    };
    Some(TriggerVolume::new(
        key.to_owned(),
        VolumeSource::Primitive,
        placement.pose,
        shape,
    ))
}
