//! Trigger volumes of scripted placed references and the player's passage through them: the
//! engine tells a reference's scripts `OnTriggerEnter` and `OnTriggerLeave` when the player
//! crosses into or out of its volume.
//!
//! Only the player moves in this engine today: NPCs stand where they are placed and physics props
//! are not followed, so only the player can set off a trigger, and the action reference of every
//! trigger event is the player.
//!
//! A volume comes from either of two sources (see [`build`]): the primitive box or sphere of the
//! placed reference, or a shape of its model on a trigger layer the player sets off. The cell
//! worker builds them in world space; detection keeps which references the player is inside and
//! reports only the edges, so standing inside repeats nothing.

mod build;

use std::collections::{HashMap, HashSet};

use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::query;
use rapier3d::parry::shape::Shape;
use rapier3d::prelude::{Capsule, Pose, SharedShape};

use crate::sim::PlayerCapsuleSpec;

pub(crate) use build::TriggerShapes;

/// Where a trigger volume comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum VolumeSource {
    /// The reference's XPRM primitive (`placed_primitives`).
    Primitive,
    /// A shape of the reference's model on a trigger layer (its collision sidecar).
    Sidecar,
}

/// One world-space trigger volume of a placed reference.
#[derive(Clone)]
pub(crate) struct TriggerVolume {
    pub(crate) key: String,
    pub(crate) source: VolumeSource,
    pose: Pose,
    shape: SharedShape,
    aabb: Aabb,
}

impl std::fmt::Debug for TriggerVolume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TriggerVolume")
            .field("key", &self.key)
            .field("source", &self.source)
            .field("aabb", &self.aabb)
            .finish_non_exhaustive()
    }
}

impl TriggerVolume {
    pub(crate) fn new(key: String, source: VolumeSource, pose: Pose, shape: SharedShape) -> Self {
        let aabb = shape.compute_aabb(&pose);
        Self {
            key,
            source,
            pose,
            shape,
            aabb,
        }
    }

    /// The engine-space box around the volume.
    #[cfg(test)]
    pub(crate) fn bounds(&self) -> (glam::Vec3, glam::Vec3) {
        (self.aabb.mins, self.aabb.maxs)
    }

    fn touches(&self, player: &PlayerCapsule) -> bool {
        if !self.aabb.intersects(&player.aabb) {
            return false;
        }
        query::intersection_test(&self.pose, &*self.shape, &player.pose, &player.shape)
            .unwrap_or_else(|unsupported| {
                crate::utils::warn_once(&format!("trigger-volume-unsupported:{}", self.key), || {
                    format!(
                        "trigger volume of {}: the player capsule cannot be tested against its shape ({unsupported}); it never fires",
                        self.key
                    )
                });
                false
            })
    }
}

/// The player's collision capsule where the last simulation step left it.
pub(crate) struct PlayerCapsule {
    pose: Pose,
    shape: Capsule,
    aabb: Aabb,
}

impl PlayerCapsule {
    pub(crate) fn new(spec: &PlayerCapsuleSpec) -> Self {
        let pose = Pose::from_translation(spec.center);
        let shape = Capsule::new_y(spec.half_cylinder, spec.radius);
        let aabb = shape.compute_aabb(&pose);
        Self { pose, shape, aabb }
    }
}

/// The player crossed into (`entered`) or out of the volume of `key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Crossing {
    pub(crate) key: String,
    pub(crate) entered: bool,
}

/// The trigger volumes of the drawn cells, by reference, and which references the player is in.
#[derive(Default)]
pub(crate) struct TriggerOccupancy {
    volumes: HashMap<String, Vec<TriggerVolume>>,
    inside: HashSet<String>,
}

impl TriggerOccupancy {
    /// Volumes of a cell that came into the world; a reference's earlier volumes are replaced.
    pub(crate) fn add(&mut self, volumes: &[TriggerVolume]) {
        let mut fresh: HashMap<String, Vec<TriggerVolume>> = HashMap::new();
        for volume in volumes {
            fresh
                .entry(volume.key.clone())
                .or_default()
                .push(volume.clone());
        }
        self.volumes.extend(fresh);
    }

    /// The volumes of `keys` leave the world; returns the references the player was inside, in
    /// key order.
    pub(crate) fn remove<'a>(&mut self, keys: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut left: Vec<String> = keys
            .into_iter()
            .filter(|key| self.volumes.remove(*key).is_some())
            .filter(|key| self.inside.remove(*key))
            .map(str::to_owned)
            .collect();
        left.sort_unstable();
        left
    }

    /// Every volume leaves the world; returns the references the player was inside, in key order.
    pub(crate) fn clear(&mut self) -> Vec<String> {
        self.volumes.clear();
        let mut left: Vec<String> = self.inside.drain().collect();
        left.sort_unstable();
        left
    }

    /// How many volumes the drawn cells hold.
    #[cfg(test)]
    pub(crate) fn volume_count(&self) -> usize {
        self.volumes.values().map(Vec::len).sum()
    }

    /// Tests the player against every volume (a box test, then the exact shapes) and returns the
    /// edges since the last test, in key order. A reference that is not `live` (disabled or
    /// destroyed) has no volume: the player is never inside it, and the player inside when it
    /// stopped being live leaves it (ASSUMED: its 3D, and with it the trigger, is gone, as when
    /// its cell unloads), so enabling it again enters it again after a leave.
    pub(crate) fn detect(
        &mut self,
        player: &PlayerCapsule,
        live: impl Fn(&str) -> bool,
    ) -> Vec<Crossing> {
        let mut crossings = Vec::new();
        for (key, volumes) in &self.volumes {
            let now = live(key) && volumes.iter().any(|volume| volume.touches(player));
            let was = self.inside.contains(key);
            if now && !was {
                self.inside.insert(key.clone());
                crossings.push(Crossing {
                    key: key.clone(),
                    entered: true,
                });
            } else if !now && was {
                self.inside.remove(key);
                crossings.push(Crossing {
                    key: key.clone(),
                    entered: false,
                });
            }
        }
        crossings.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        crossings
    }
}

#[cfg(test)]
mod tests;
