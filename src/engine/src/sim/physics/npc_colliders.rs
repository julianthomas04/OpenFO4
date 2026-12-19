//! The colliders of the NPC bodies in the physics world: standing capsules that only the player
//! collides with. They belong to a group of their own that no scene query sees, solve nothing
//! (dynamic props pass through them) and move only when the body that owns one tells the world.
//! Whether they exist for the player at all is the setting [`PhysicsContext::solid_npc_bodies`].
//!
//! A moved or switched collider needs one pipeline step before a query sees it. The step is owed
//! through its own flag, not the one of the static scene: the generation of the queryable scene
//! must stay put, or every sleeping body would wake each time a body moves.

use rapier3d::prelude::*;

use super::PhysicsContext;
use crate::sim::mirror::NPC_BODY_GROUP;

impl PhysicsContext {
    /// Adds the collider of an NPC body: `capsule` in the frame of the body position. It is
    /// switched off until [`place_npc_body_collider`](Self::place_npc_body_collider) says where
    /// it stands.
    pub(in crate::sim) fn insert_npc_body_collider(&mut self, capsule: &Capsule) -> ColliderHandle {
        self.npc_colliders_changed = true;
        self.world.insert_collider(
            ColliderBuilder::new(SharedShape::new(*capsule))
                .collision_groups(InteractionGroups::new(
                    NPC_BODY_GROUP,
                    Group::ALL,
                    InteractionTestMode::And,
                ))
                .solver_groups(InteractionGroups::none())
                .enabled(false),
            None,
        )
    }

    /// Puts the collider at `pose` and on, or off when `pose` is `None`.
    pub(in crate::sim) fn place_npc_body_collider(
        &mut self,
        handle: ColliderHandle,
        pose: Option<Pose>,
    ) {
        let Some(collider) = self.world.colliders.get_mut(handle) else {
            return;
        };
        if let Some(pose) = pose {
            collider.set_position(pose);
        }
        collider.set_enabled(pose.is_some());
        self.npc_colliders_changed = true;
    }

    pub(in crate::sim) fn remove_npc_body_collider(&mut self, handle: ColliderHandle) {
        if self.world.remove_collider(handle).is_some() {
            self.npc_colliders_changed = true;
        }
    }

    /// Whether `handle` is the collider of an NPC body.
    pub(in crate::sim) fn is_npc_body_collider(&self, handle: ColliderHandle) -> bool {
        self.world.colliders.get(handle).is_some_and(|collider| {
            collider
                .collision_groups()
                .memberships
                .intersects(NPC_BODY_GROUP)
        })
    }

    /// Whether the bodies of NPCs are solid for the player. Off, no collider of a body is ever
    /// switched on.
    pub(in crate::sim) fn solid_npc_bodies(&self) -> bool {
        self.solid_npc_bodies
    }

    pub(in crate::sim) fn set_solid_npc_bodies(&mut self, solid: bool) {
        self.solid_npc_bodies = solid;
    }
}
