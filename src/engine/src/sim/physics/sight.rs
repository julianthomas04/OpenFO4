//! Sight lines between a point and a reference: geometry only, no field of view and no size of the
//! seer.

use glam::Vec3;
use rapier3d::prelude::*;

use super::{PhysicsContext, REF_BITS, cast_scene_segment};
use crate::sim::mirror::scene_query_filter;

impl PhysicsContext {
    /// The centre of the box around every collider of the reference `ref_key`; `None` while none
    /// of them is loaded.
    fn reference_center(&self, ref_key: &str) -> Option<Vec3> {
        let ref_bits = self.packed_ref_key(ref_key)?;
        self.world
            .colliders
            .iter()
            .filter(|(_, collider)| collider.user_data & REF_BITS == ref_bits)
            .map(|(_, collider)| collider.compute_aabb())
            .reduce(|merged, bounds| merged.merged(&bounds))
            .map(|bounds| (bounds.mins + bounds.maxs) * 0.5)
    }

    /// Whether `from` sees the centre of the reference `ref_key`: the first thing the straight
    /// line from `from` to that centre meets is a collider of the reference itself, or nothing.
    /// `None` while the reference has no collider loaded, so there is nothing to look at.
    pub fn sees_reference(&self, from: Vec3, ref_key: &str) -> Option<bool> {
        let center = self.reference_center(ref_key)?;
        let Some((handle, dist)) =
            cast_scene_segment(&self.world, from, center, scene_query_filter())
        else {
            return Some(true);
        };
        let first = self.attribute(handle, dist).and_then(|probe| probe.ref_id);
        Some(first.as_deref() == Some(ref_key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::physics::test_support::{
        GROUND_CELL, bake, box_shape, ground_batch, object_group, pinned_group, placement,
        run_ticks, wake_context,
    };

    const POD_PATH: &str = "meshes\\pod.glb";
    const WALL_PATH: &str = "meshes\\wall.glb";
    const POD: &str = "0A0001:Fallout4.esm";
    const OTHER_POD: &str = "0A0002:Fallout4.esm";
    const WALL: &str = "0B0001:Fallout4.esm";
    const EYE: Vec3 = Vec3::new(100.0, 5.0, -100.0);

    /// A pod 10 units in front of the eye along +X, and a wall or another pod halfway between them
    /// when asked.
    fn world(blocker: Option<&str>) -> PhysicsContext {
        let mut batch = ground_batch();
        let mut pods = vec![placement(POD, Vec3::new(110.0, 5.0, -100.0))];
        if blocker == Some(OTHER_POD) {
            pods.push(placement(OTHER_POD, Vec3::new(105.0, 5.0, -100.0)));
        }
        batch.objects.push(pinned_group(POD_PATH, pods));
        if blocker == Some(WALL) {
            batch.objects.push(object_group(
                WALL_PATH,
                vec![placement(WALL, Vec3::new(105.0, 5.0, -100.0))],
                false,
                None,
            ));
        }
        let baked = bake(
            &batch,
            &[
                (POD_PATH, vec![box_shape(0.5)]),
                (WALL_PATH, vec![box_shape(1.0)]),
            ],
        );
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        run_ticks(&mut context, 1);
        context
    }
    #[test]
    fn a_reference_in_the_open_is_seen() {
        assert_eq!(world(None).sees_reference(EYE, POD), Some(true));
    }

    #[test]
    fn a_wall_between_the_eye_and_the_reference_hides_it() {
        assert_eq!(world(Some(WALL)).sees_reference(EYE, POD), Some(false));
    }

    #[test]
    fn another_reference_in_the_way_hides_it_while_it_is_seen_itself() {
        let context = world(Some(OTHER_POD));

        assert_eq!(context.sees_reference(EYE, POD), Some(false));
        assert_eq!(context.sees_reference(EYE, OTHER_POD), Some(true));
    }

    #[test]
    fn a_reference_without_a_loaded_collider_cannot_be_seen_or_hidden() {
        let context = world(None);

        assert_eq!(context.sees_reference(EYE, "0A0099:Fallout4.esm"), None);
        assert_eq!(context.sees_reference(EYE, "not a form key"), None);
    }
}
