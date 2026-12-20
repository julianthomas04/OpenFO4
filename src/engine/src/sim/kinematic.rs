//! Kinematic rigid bodies for animated parts (door leaves, container lids).
//! A placement's shapes that follow an animated joint ride one
//! `KinematicPositionBased` body per joint; the renderer's animation tick
//! commands each body's world pose and rapier sweeps it there, pushing the
//! player and clutter instead of teleporting through them.

use std::collections::HashMap;

use glam::{Quat, Vec3};
use rapier3d::prelude::*;

use super::bake::CachedShape;
use super::collider_user_data::ColliderTag;
use super::commands::KinematicPose;
use super::sound_pose::{pose_is_sound, vec_is_sound};
use super::{CellGrid, EntityId};

/// Steps owed after a pose command: one for the body to reach its target, one
/// for the broad phase and contact pairs to see the new position.
const SETTLE_STEPS: u8 = 2;

#[derive(Debug, thiserror::Error)]
pub(crate) enum KinematicError {
    #[error("kinematic body for entity {entity:?} joint {joint} is missing from the physics world")]
    BodyMissing { entity: EntityId, joint: u16 },
    #[error("non-finite kinematic pose for entity {entity:?} joint {joint}")]
    NonFinitePose { entity: EntityId, joint: u16 },
}

struct PartBody {
    joint: u16,
    handle: RigidBodyHandle,
}

/// Where a watched body stood before a physics step.
#[derive(Copy, Clone)]
pub(crate) struct PoseBeforeStep {
    body: RigidBodyHandle,
    pose: Pose,
}

/// The rigid motion of a body across one physics step.
#[derive(Copy, Clone, Debug)]
pub(crate) struct BodyMotion {
    body: RigidBodyHandle,
    before: Pose,
    after: Pose,
}

impl BodyMotion {
    /// How far the point `point`, fixed to the body as it stood before the step, moved with the
    /// body: its translation and its turn about the body position.
    pub fn displacement_at(&self, point: Vec3) -> Vec3 {
        let turn = self.after.rotation * self.before.rotation.inverse();
        self.after.translation + turn * (point - self.before.translation) - point
    }
}

#[derive(Default)]
pub(crate) struct KinematicBodies {
    /// The body whose motion across each physics step is recorded: the one the player stands on.
    watched: Option<RigidBodyHandle>,
    /// The motion of the watched body across the last physics step, until it is taken.
    motion: Option<BodyMotion>,
    by_entity: HashMap<EntityId, Vec<PartBody>>,
    /// Entities each cell owns, so `remove_cell` despawns their bodies.
    by_cell: HashMap<CellGrid, Vec<EntityId>>,
    /// Last pose commanded per (entity, joint), so bodies built after the
    /// command (their cell reloaded) start where the part visually is. Kept
    /// until the renderer releases the entity.
    last_poses: HashMap<(EntityId, u16), (Vec3, Quat)>,
    steps_owed: u8,
}

impl KinematicBodies {
    #[cfg(test)]
    pub fn body_for(&self, entity: EntityId, joint: u16) -> Option<RigidBodyHandle> {
        self.by_entity
            .get(&entity)?
            .iter()
            .find(|part| part.joint == joint)
            .map(|part| part.handle)
    }

    /// Builds the entity's bodies (one per distinct joint among `shapes`) at
    /// `refr_pose` and attaches every shape as a collider. Returns the number
    /// of bodies the entity now owns.
    pub fn attach(
        &mut self,
        world: &mut PhysicsWorld,
        grid: CellGrid,
        entity: EntityId,
        refr_pose: Pose,
        shapes: &[&CachedShape],
        tag: &ColliderTag,
    ) -> usize {
        let bodies = self.by_entity.entry(entity).or_default();
        for cached in shapes {
            let Some(joint) = cached.joint else { continue };
            let handle = if let Some(part) = bodies.iter().find(|part| part.joint == joint) {
                part.handle
            } else {
                let start_pose = self
                    .last_poses
                    .get(&(entity, joint))
                    .map_or(refr_pose, |&(translation, rotation)| {
                        Pose::from_parts(translation, rotation)
                    });
                if !pose_is_sound(&start_pose) {
                    crate::utils::warn_once(
                        &format!("kinematic: non-finite start pose {entity:?} joint {joint}"),
                        || {
                            format!(
                                "kinematic: entity {entity:?} joint {joint} has a non-finite start pose; its animated colliders are skipped"
                            )
                        },
                    );
                    continue;
                }
                let handle = world
                    .insert_body(RigidBodyBuilder::kinematic_position_based().pose(start_pose));
                bodies.push(PartBody { joint, handle });
                handle
            };
            let collider = ColliderBuilder::new(cached.shape.clone())
                .position(cached.local_pose)
                .user_data(tag.user_data(cached.material));
            world.insert_collider(collider, Some(handle));
        }
        let count = bodies.len();
        if count == 0 {
            self.by_entity.remove(&entity);
        } else {
            let owned = self.by_cell.entry(grid).or_default();
            if !owned.contains(&entity) {
                owned.push(entity);
            }
        }
        count
    }

    /// Aims each body at its commanded pose for the next step. Poses for
    /// entities without bodies (collision ring smaller than the render ring)
    /// are expected and skipped.
    pub fn set_poses(&mut self, world: &mut PhysicsWorld, poses: &[KinematicPose]) {
        for pose in poses {
            match self.set_pose(world, pose) {
                Ok(true) => self.steps_owed = SETTLE_STEPS,
                Ok(false) => {}
                Err(error) => {
                    crate::utils::warn_once(&format!("kinematic:{error}"), || error.to_string());
                }
            }
        }
    }

    fn set_pose(
        &mut self,
        world: &mut PhysicsWorld,
        pose: &KinematicPose,
    ) -> Result<bool, KinematicError> {
        let KinematicPose {
            entity,
            joint,
            translation,
            rotation,
        } = *pose;
        let usable = vec_is_sound(translation)
            && rotation.is_finite()
            && rotation.length_squared() > f32::EPSILON;
        if !usable {
            return Err(KinematicError::NonFinitePose { entity, joint });
        }
        let rotation = rotation.normalize();
        self.last_poses
            .insert((entity, joint), (translation, rotation));
        let Some(part) = self
            .by_entity
            .get(&entity)
            .and_then(|parts| parts.iter().find(|p| p.joint == joint))
        else {
            return Ok(false);
        };
        let body = world
            .bodies
            .get_mut(part.handle)
            .ok_or(KinematicError::BodyMissing { entity, joint })?;
        body.set_next_kinematic_position(Pose::from_parts(translation, rotation));
        Ok(true)
    }

    /// Forgets the remembered poses of entities the renderer no longer animates.
    pub fn release_entities(&mut self, entities: &[EntityId]) {
        self.last_poses
            .retain(|(entity, _), _| !entities.contains(entity));
    }

    pub fn release_all(&mut self) {
        self.last_poses.clear();
    }

    /// Records the motion of `body` across every physics step from now on, and nothing of the
    /// body watched before; `None` stops watching. Watching the body that is watched already
    /// changes nothing, so a caller may name its body every tick.
    pub fn watch(&mut self, body: Option<RigidBodyHandle>) {
        if self.watched == body {
            return;
        }
        self.watched = body;
        self.motion = None;
    }

    /// The pose of the watched body before the physics step about to run.
    pub fn pose_before_step(&self, world: &PhysicsWorld) -> Option<PoseBeforeStep> {
        let body = self.watched?;
        Some(PoseBeforeStep {
            body,
            pose: *world.bodies.get(body)?.position(),
        })
    }

    /// Records what the physics step that just ran did to the watched body. Replaces a motion
    /// nobody took: a body that moved over two steps in a row has only the last one to give.
    pub fn record_motion(&mut self, world: &PhysicsWorld, before: Option<PoseBeforeStep>) {
        self.motion = before.and_then(|before| {
            Some(BodyMotion {
                body: before.body,
                before: before.pose,
                after: *world.bodies.get(before.body)?.position(),
            })
        });
    }

    /// The motion recorded for `body` by the last physics step. Only the watched body has one,
    /// and the recording is empty afterwards: a step that did not run records nothing, so the
    /// caller never applies a motion twice.
    pub fn take_motion(&mut self, body: RigidBodyHandle) -> Option<BodyMotion> {
        let motion = self.motion.take()?;
        (motion.body == body && self.watched == Some(body)).then_some(motion)
    }

    fn stop_watching(&mut self, removed: RigidBodyHandle) {
        if self.watched == Some(removed) {
            self.watch(None);
        }
    }

    /// Despawns the cell's bodies (and their colliders); true if any existed.
    pub fn remove_cell(&mut self, world: &mut PhysicsWorld, grid: CellGrid) -> bool {
        let Some(entities) = self.by_cell.remove(&grid) else {
            return false;
        };
        for entity in entities {
            for part in self.by_entity.remove(&entity).unwrap_or_default() {
                self.stop_watching(part.handle);
                world.remove_body(part.handle);
            }
        }
        true
    }

    /// Despawns the bodies of one entity of the cell (a reference a script disabled); true if
    /// any existed.
    pub fn remove_entity(
        &mut self,
        world: &mut PhysicsWorld,
        grid: CellGrid,
        entity: EntityId,
    ) -> bool {
        let Some(parts) = self.by_entity.remove(&entity) else {
            return false;
        };
        for part in parts {
            self.stop_watching(part.handle);
            world.remove_body(part.handle);
        }
        if let Some(owned) = self.by_cell.get_mut(&grid) {
            owned.retain(|owned| *owned != entity);
            if owned.is_empty() {
                self.by_cell.remove(&grid);
            }
        }
        true
    }

    pub fn needs_step(&self) -> bool {
        self.steps_owed > 0
    }

    pub fn step_done(&mut self) {
        self.steps_owed = self.steps_owed.saturating_sub(1);
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
mod tests {
    use super::*;

    const CELL: CellGrid = (3, -2);
    const DOOR: EntityId = EntityId(42);

    fn door_shape(joint: Option<u16>) -> CachedShape {
        CachedShape {
            shape: SharedShape::cuboid(1.0, 2.0, 0.1),
            local_pose: Pose::IDENTITY,
            joint,
            material: 0,
        }
    }

    fn pose_command(entity: EntityId, joint: u16, translation: Vec3) -> KinematicPose {
        KinematicPose {
            entity,
            joint,
            translation,
            rotation: Quat::IDENTITY,
        }
    }

    fn attach(
        bodies: &mut KinematicBodies,
        world: &mut PhysicsWorld,
        shapes: &[CachedShape],
        refr: Vec3,
    ) -> usize {
        let tag = ColliderTag::new(0, shapes.iter().map(|shape| shape.material), |material| {
            material + 1
        });
        let refs: Vec<&CachedShape> = shapes.iter().collect();
        bodies.attach(world, CELL, DOOR, Pose::from_translation(refr), &refs, &tag)
    }

    #[test]
    fn each_collider_carries_the_slot_of_its_own_material() {
        use super::super::collider_user_data::unpack_path;
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        let shapes = [
            CachedShape {
                material: 7,
                ..door_shape(Some(1))
            },
            CachedShape {
                material: 9,
                ..door_shape(Some(1))
            },
        ];
        attach(&mut bodies, &mut world, &shapes, Vec3::ZERO);
        let mut slots: Vec<u32> = world
            .colliders
            .iter()
            .map(|(_, collider)| unpack_path(collider.user_data))
            .collect();
        slots.sort_unstable();
        assert_eq!(slots, [8, 10]);
    }

    fn only_body_position(world: &PhysicsWorld) -> Vec3 {
        let (_, body) = world.bodies.iter().next().expect("one body");
        body.translation()
    }

    #[test]
    fn attach_builds_one_body_per_distinct_joint() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        let shapes = [
            door_shape(Some(1)),
            door_shape(Some(1)),
            door_shape(Some(2)),
        ];
        assert_eq!(attach(&mut bodies, &mut world, &shapes, Vec3::ZERO), 2);
        assert_eq!(world.bodies.len(), 2);
        assert_eq!(world.colliders.len(), 3);
    }

    #[test]
    fn removing_the_only_entity_of_a_cell_leaves_the_cell_owning_nothing() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);

        assert!(bodies.remove_entity(&mut world, CELL, DOOR));

        assert_eq!(world.bodies.len(), 0);
        assert!(!bodies.remove_entity(&mut world, CELL, DOOR));
        assert!(
            !bodies.remove_cell(&mut world, CELL),
            "nothing is left for the cell to remove"
        );
    }

    #[test]
    fn attach_ignores_shapes_that_follow_no_joint() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        assert_eq!(
            attach(&mut bodies, &mut world, &[door_shape(None)], Vec3::ZERO),
            0
        );
        assert_eq!(world.bodies.len(), 0);
        assert!(
            !bodies.remove_cell(&mut world, CELL),
            "an entity without bodies owns nothing"
        );
    }

    #[test]
    fn a_pose_command_moves_the_body_to_the_target_on_the_next_step() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1))],
            Vec3::new(1.0, 0.0, 0.0),
        );
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(4.0, 1.0, 0.0))],
        );
        world.step();
        assert!(only_body_position(&world).abs_diff_eq(Vec3::new(4.0, 1.0, 0.0), 1e-4));
    }

    #[test]
    fn a_pose_command_owes_exactly_two_settle_steps() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);
        assert!(!bodies.needs_step());
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::X)]);
        assert!(bodies.needs_step());
        bodies.step_done();
        assert!(bodies.needs_step());
        bodies.step_done();
        assert!(!bodies.needs_step());
        bodies.step_done();
        assert!(!bodies.needs_step(), "saturates instead of underflowing");
    }

    #[test]
    fn poses_for_entities_without_bodies_are_skipped_without_owing_steps() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::X)]);
        assert!(!bodies.needs_step());
    }

    #[test]
    fn a_zero_rotation_is_rejected_and_a_scaled_one_is_normalised() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);
        let command = |rotation| KinematicPose {
            rotation,
            ..pose_command(DOOR, 1, Vec3::X)
        };
        bodies.set_poses(&mut world, &[command(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0))]);
        assert!(!bodies.needs_step(), "a zero quaternion cannot be aimed at");
        bodies.set_poses(&mut world, &[command(Quat::from_xyzw(0.0, 0.0, 0.0, 3.0))]);
        world.step();
        let (_, body) = world.bodies.iter().next().expect("one body");
        assert!(body.rotation().is_normalized());
    }

    #[test]
    fn a_part_with_a_non_finite_start_pose_gets_no_body() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        let nan = Vec3::new(f32::NAN, 0.0, 0.0);
        assert_eq!(
            attach(&mut bodies, &mut world, &[door_shape(Some(1))], nan),
            0
        );
        assert_eq!(world.bodies.len(), 0);
        assert_eq!(world.colliders.len(), 0);
    }

    #[test]
    fn non_finite_poses_are_rejected_and_leave_the_body_where_it_was() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1))],
            Vec3::new(2.0, 0.0, 0.0),
        );
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(f32::NAN, 0.0, 0.0))],
        );
        world.step();
        assert!(!bodies.needs_step());
        assert!(only_body_position(&world).abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-6));
    }

    #[test]
    fn bodies_built_after_a_pose_command_start_at_the_remembered_pose() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(7.0, 0.0, 0.0))],
        );
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);
        assert!(only_body_position(&world).abs_diff_eq(Vec3::new(7.0, 0.0, 0.0), 1e-6));
    }

    #[test]
    fn releasing_an_entity_forgets_its_remembered_pose() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(7.0, 0.0, 0.0))],
        );
        bodies.release_entities(&[DOOR]);
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1))],
            Vec3::new(1.0, 0.0, 0.0),
        );
        assert!(only_body_position(&world).abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-6));
    }

    #[test]
    fn releasing_everything_forgets_every_remembered_pose() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(7.0, 0.0, 0.0))],
        );
        bodies.release_all();
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);
        assert!(only_body_position(&world).abs_diff_eq(Vec3::ZERO, 1e-6));
    }

    #[test]
    fn releasing_another_entity_keeps_the_remembered_pose() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(7.0, 0.0, 0.0))],
        );
        bodies.release_entities(&[EntityId(99)]);
        attach(&mut bodies, &mut world, &[door_shape(Some(1))], Vec3::ZERO);
        assert!(only_body_position(&world).abs_diff_eq(Vec3::new(7.0, 0.0, 0.0), 1e-6));
    }

    #[test]
    fn removing_a_cell_despawns_its_bodies_and_colliders() {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1)), door_shape(Some(2))],
            Vec3::ZERO,
        );
        assert!(bodies.remove_cell(&mut world, CELL));
        assert_eq!(world.bodies.len(), 0);
        assert_eq!(world.colliders.len(), 0);
        assert!(
            !bodies.remove_cell(&mut world, CELL),
            "second removal finds nothing"
        );
    }

    fn body_of(world: &PhysicsWorld, index: usize) -> RigidBodyHandle {
        world
            .bodies
            .iter()
            .map(|(handle, _)| handle)
            .nth(index)
            .expect("a body")
    }

    /// One physics step the way `PhysicsContext::step` runs it around the recorder.
    fn step_recording(world: &mut PhysicsWorld, bodies: &mut KinematicBodies) {
        let before = bodies.pose_before_step(world);
        world.step();
        bodies.record_motion(world, before);
    }

    /// A world with two doors, joints 1 and 2, and the handles of their bodies.
    fn world_with_two_doors() -> (
        PhysicsWorld,
        KinematicBodies,
        RigidBodyHandle,
        RigidBodyHandle,
    ) {
        let mut world = PhysicsWorld::new();
        let mut bodies = KinematicBodies::default();
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1)), door_shape(Some(2))],
            Vec3::ZERO,
        );
        let first = body_of(&world, 0);
        let second = body_of(&world, 1);
        (world, bodies, first, second)
    }

    #[test]
    fn a_watched_body_has_the_motion_of_the_step_that_moved_it_and_it_is_taken_once() {
        let (mut world, mut bodies, first, _) = world_with_two_doors();
        bodies.watch(Some(first));
        bodies.set_poses(
            &mut world,
            &[pose_command(DOOR, 1, Vec3::new(0.0, 0.4, 0.0))],
        );
        step_recording(&mut world, &mut bodies);

        let motion = bodies.take_motion(first).expect("the step moved the body");

        assert!(
            motion
                .displacement_at(Vec3::ZERO)
                .abs_diff_eq(Vec3::new(0.0, 0.4, 0.0), 1e-5)
        );
        assert!(bodies.take_motion(first).is_none(), "taken once");
    }

    #[test]
    fn a_motion_recorded_for_one_body_is_not_taken_for_another() {
        let (mut world, mut bodies, first, second) = world_with_two_doors();
        bodies.watch(Some(first));
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::Y)]);
        step_recording(&mut world, &mut bodies);

        assert!(bodies.take_motion(second).is_none());
        assert!(
            bodies.take_motion(first).is_none(),
            "asking for the wrong body empties the record"
        );
    }

    #[test]
    fn watching_anything_forgets_the_motion_recorded_before() {
        let (mut world, mut bodies, first, second) = world_with_two_doors();
        bodies.watch(Some(first));
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::Y)]);
        step_recording(&mut world, &mut bodies);

        bodies.watch(Some(second));

        assert!(bodies.take_motion(first).is_none());
        assert!(bodies.take_motion(second).is_none());
    }

    #[test]
    fn a_body_that_is_not_watched_records_nothing() {
        let (mut world, mut bodies, first, _) = world_with_two_doors();
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::Y)]);
        step_recording(&mut world, &mut bodies);

        assert!(bodies.take_motion(first).is_none());
    }

    #[test]
    fn watching_the_body_that_is_watched_keeps_its_recorded_motion() {
        let (mut world, mut bodies, first, _) = world_with_two_doors();
        bodies.watch(Some(first));
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::Y)]);
        step_recording(&mut world, &mut bodies);

        bodies.watch(Some(first));

        assert!(bodies.take_motion(first).is_some());
    }

    #[test]
    fn a_removed_body_is_no_longer_watched() {
        let (mut world, mut bodies, first, _) = world_with_two_doors();
        bodies.watch(Some(first));
        bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::Y)]);
        step_recording(&mut world, &mut bodies);

        assert!(bodies.remove_entity(&mut world, CELL, DOOR));

        assert!(
            bodies.take_motion(first).is_none(),
            "the motion recorded for the removed body is still there to take"
        );
    }
    #[test]
    fn the_displacement_of_a_point_follows_the_translation_and_the_turn_of_the_body() {
        let point = Vec3::new(3.0, -2.0, 1.0);
        let before = Pose::from_parts(Vec3::new(1.0, 5.0, -4.0), Quat::IDENTITY);
        let turn = Quat::from_rotation_z(8.0_f32.to_radians());
        let after = Pose::from_parts(Vec3::new(2.0, 5.5, -4.0), turn);
        let motion = BodyMotion {
            body: RigidBodyHandle::invalid(),
            before,
            after,
        };

        let at_the_body_position = motion.displacement_at(before.translation);
        let at_the_point = motion.displacement_at(point);

        assert!(at_the_body_position.abs_diff_eq(after.translation - before.translation, 1e-5));
        let expected = after.translation + turn * (point - before.translation) - point;
        assert!(at_the_point.abs_diff_eq(expected, 1e-5));
        assert!(
            (at_the_point - at_the_body_position).length() > 0.1,
            "a point away from the body position also swings with the turn"
        );
    }

    #[test]
    fn a_closing_door_pushes_a_dynamic_body_instead_of_passing_through_it() {
        let mut world = PhysicsWorld::new();
        world.gravity = Vec3::ZERO;
        let mut bodies = KinematicBodies::default();
        attach(
            &mut bodies,
            &mut world,
            &[door_shape(Some(1))],
            Vec3::new(-5.0, 0.0, 0.0),
        );
        let crate_body =
            world.insert_body(RigidBodyBuilder::dynamic().translation(Vec3::new(0.0, 0.0, 0.0)));
        world.insert_collider(ColliderBuilder::cuboid(0.5, 0.5, 0.5), Some(crate_body));
        for step in 1..=60 {
            let x = -5.0 + step as f32 * 0.1;
            bodies.set_poses(&mut world, &[pose_command(DOOR, 1, Vec3::new(x, 0.0, 0.0))]);
            world.step();
        }
        assert!(
            world.bodies[crate_body].translation().x > 0.5,
            "the door swept 1 unit past the crate's start; it must have been shoved"
        );
    }
}
