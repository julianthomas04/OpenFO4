//! The scene a character's collide-and-slide runs in: everything it walks on and slides along,
//! seen through the filter of the movers (`mirror::mover_scene_query_filter`). A character that
//! stands on a kinematic body runs it on a scene in which the library's own carry is off, so that
//! the lift of `kinematic_carry` is the only mechanism that moves it with that body.
//!
//! The library carries a character with every kinematic collider within its prediction distance,
//! inside the cast loop of `KinematicCharacterController::move_shape`: it adds the tangential and
//! the normal velocity of the collider's body, and reads the body only through the body set of
//! the query pipeline. A pipeline over an empty body set carries nothing and still casts,
//! depenetrates and honours `exclude_rigid_body`. Flags that test the type of a body read the set
//! too, so the dynamic bodies, which the movers never collide with, are kept out by a predicate
//! over the real set instead. The canaries below pin each of these facts to the library version
//! in use; the way out of the trick is an upstream option to switch the kinematic friction off.

use rapier3d::prelude::*;

use super::furniture_exemption::Exemption;
use super::mirror::mover_scene_query_filter;
use super::physics::PhysicsContext;

/// The longest desired translation the library treats as no translation: it casts nothing and
/// pushes the character out of what it overlaps instead.
pub(super) const ZERO_DESIRED: f32 = 1.0e-5;

#[derive(Copy, Clone)]
enum Friction<'a> {
    /// The library carries the character with the kinematic bodies it touches.
    Library,
    /// It does not: the pipeline reads this empty set instead of the bodies of the world.
    Off(&'a RigidBodySet),
}

/// The colliders a character moves through, and whether the library carries it along with the
/// kinematic bodies among them.
#[derive(Copy, Clone)]
pub(super) struct MoverScene<'a> {
    physics: &'a PhysicsContext,
    sees_npc_bodies: bool,
    omits_ragdoll_props: bool,
    friction: Friction<'a>,
    support: Option<RigidBodyHandle>,
    hidden: Option<RigidBodyHandle>,
    /// What the character occupies furniture with: none of the colliders it covers is part of the
    /// scene.
    exempt: Exemption<'a>,
}

impl<'a> MoverScene<'a> {
    /// The scene of a character the library carries: every static and kinematic collider, and
    /// the colliders of NPC bodies when the character `sees_npc_bodies`.
    pub(super) fn library(physics: &'a PhysicsContext, sees_npc_bodies: bool) -> Self {
        Self {
            physics,
            sees_npc_bodies,
            omits_ragdoll_props: false,
            friction: Friction::Library,
            support: None,
            hidden: None,
            exempt: Exemption::default(),
        }
    }

    /// The same colliders for a character standing on `support`, with the library's carry off.
    /// `no_bodies` is the empty set the pipeline reads, held by the caller on its stack.
    pub(super) fn carried(
        physics: &'a PhysicsContext,
        sees_npc_bodies: bool,
        no_bodies: &'a RigidBodySet,
        support: RigidBodyHandle,
    ) -> Self {
        Self {
            friction: Friction::Off(no_bodies),
            support: Some(support),
            ..Self::library(physics, sees_npc_bodies)
        }
    }

    /// This scene with or without the colliders of ragdolls (the static ones a ragdoll-capable
    /// placement keeps until its bodies spawn, and its bodies): a scene that omits them is one the
    /// character neither stands on nor is pushed out of them in.
    pub(super) fn omitting_ragdoll_props(self, omits: bool) -> Self {
        Self {
            omits_ragdoll_props: omits,
            ..self
        }
    }

    /// This scene without the colliders of the support: what a character standing on it is lifted
    /// through, and what its push-out leaves alone.
    pub(super) fn without_support(self) -> Self {
        Self {
            hidden: self.support,
            ..self
        }
    }

    /// This scene without any collider of the reference whose packed bits are `reference`, while
    /// the character occupies it as furniture; `None` exempts nothing.
    pub(super) fn exempting(self, reference: Option<u128>) -> Self {
        Self {
            exempt: self.exempt.of_reference(reference),
            ..self
        }
    }

    /// This scene without the colliders in `overlapped`: what the capsule of a character that
    /// occupies furniture overlaps at the start of its step.
    pub(super) fn exempting_overlapped(self, overlapped: &'a [ColliderHandle]) -> Self {
        Self {
            exempt: self.exempt.of_overlapped(overlapped),
            ..self
        }
    }

    /// The colliders of the scene that `capsule` at `pose` overlaps.
    pub(super) fn overlapping(&self, capsule: &Capsule, pose: Pose) -> Vec<ColliderHandle> {
        self.queries(|queries| {
            queries
                .intersect_shape(pose, capsule)
                .map(|(handle, _)| handle)
                .collect()
        })
    }

    pub(super) fn physics(&self) -> &'a PhysicsContext {
        self.physics
    }

    /// Runs `run` over the queries of the scene.
    pub(super) fn queries<R>(&self, run: impl FnOnce(&QueryPipeline<'_>) -> R) -> R {
        let world = &self.physics.world;
        let bodies = &world.bodies;
        let exempt = self.exempt;
        let friction_off = matches!(self.friction, Friction::Off(_));
        let keeps = |handle: ColliderHandle, collider: &Collider| {
            let exempted = exempt.covers(handle, collider);
            let dynamic = friction_off
                && collider
                    .parent()
                    .and_then(|body| bodies.get(body))
                    .is_some_and(RigidBody::is_dynamic);
            !exempted && !dynamic
        };
        let mut filter = mover_scene_query_filter(self.sees_npc_bodies, self.omits_ragdoll_props);
        filter.exclude_rigid_body = self.hidden;
        if !exempt.is_empty() || friction_off {
            filter.predicate = Some(&keeps);
        }
        match self.friction {
            Friction::Library => run(&world.query_pipeline_with_filter(filter)),
            Friction::Off(no_bodies) => {
                filter.flags.remove(QueryFilterFlags::EXCLUDE_DYNAMIC);
                let mut queries = world.query_pipeline_with_filter(filter);
                queries.bodies = no_bodies;
                run(&queries)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rapier3d::control::{CharacterLength, KinematicCharacterController};

    use super::*;
    use crate::sim::FIXED_DT;
    use crate::sim::collider_user_data::pack_ref;
    use crate::sim::mirror::{KinematicMirror, NPC_BODY_GROUP};

    const DECK_HALF: Vec3 = Vec3::new(20.0, 0.5, 20.0);
    /// How far a kinematic body travels in the step that gives it its velocity.
    const STEP_TRAVEL: f32 = 0.32;
    const CAPSULE_HALF_HEIGHT: f32 = 1.0;
    const CAPSULE_RADIUS: f32 = 0.5;
    const OFFSET: f32 = 0.05;
    /// A far wall for the character to be stopped by: the library only carries a character after
    /// a cast hit.
    const WALL_AT_Z: f32 = 3.0;
    /// The effect of the library's carry is at least this much of the body's travel.
    const CARRIED_AT_LEAST: f32 = 0.9 * STEP_TRAVEL;
    /// Nothing carried: the character only moves by what the test asks for.
    const NOT_CARRIED_BELOW: f32 = 0.01;

    fn controller() -> KinematicCharacterController {
        KinematicCharacterController {
            offset: CharacterLength::Absolute(OFFSET),
            autostep: None,
            snap_to_ground: None,
            ..KinematicCharacterController::default()
        }
    }

    fn capsule() -> Capsule {
        Capsule::new_y(CAPSULE_HALF_HEIGHT, CAPSULE_RADIUS)
    }

    fn weightless_world() -> PhysicsWorld {
        let mut world = PhysicsWorld::new();
        world.integration_parameters.dt = FIXED_DT;
        world.gravity = Vec3::ZERO;
        world
    }

    fn add_box(
        world: &mut PhysicsWorld,
        body: RigidBodyBuilder,
        at: Vec3,
        half: Vec3,
    ) -> RigidBodyHandle {
        let handle = world.insert_body(body.translation(at));
        world.insert_collider(
            ColliderBuilder::cuboid(half.x, half.y, half.z),
            Some(handle),
        );
        handle
    }

    fn fixed_wall_at_z(world: &mut PhysicsWorld, z: f32) {
        add_box(
            world,
            RigidBodyBuilder::fixed(),
            Vec3::new(0.0, 0.0, z + 5.0),
            Vec3::new(30.0, 30.0, 5.0),
        );
    }

    /// Gives a kinematic body, centred at the origin, the velocity of moving by `travel` in one step.
    fn moving_kinematic(
        world: &mut PhysicsWorld,
        at: Vec3,
        half: Vec3,
        travel: Vec3,
    ) -> RigidBodyHandle {
        let handle = add_box(
            world,
            RigidBodyBuilder::kinematic_position_based(),
            at,
            half,
        );
        world.bodies[handle].set_next_kinematic_translation(at + travel);
        world.step();
        handle
    }

    fn move_character(
        world: &PhysicsWorld,
        bodies: Option<&RigidBodySet>,
        from: Vec3,
        desired: Vec3,
    ) -> Vec3 {
        let mut queries = world.query_pipeline();
        if let Some(bodies) = bodies {
            queries.bodies = bodies;
        }
        controller()
            .move_shape(
                FIXED_DT,
                &queries,
                &capsule(),
                &Pose::from_translation(from),
                desired,
                |_| {},
            )
            .translation
    }

    /// A character that stands on a deck moving along `deck_travel` and walks at a wall: the
    /// library adds the deck's tangential velocity to what is left of the walk after the hit.
    fn walk_at_wall_over_deck(bodies: Option<&RigidBodySet>) -> Vec3 {
        let mut world = weightless_world();
        fixed_wall_at_z(&mut world, WALL_AT_Z);
        moving_kinematic(
            &mut world,
            -Vec3::Y * DECK_HALF.y,
            DECK_HALF,
            Vec3::X * STEP_TRAVEL,
        );
        let standing = Vec3::Y * (CAPSULE_HALF_HEIGHT + CAPSULE_RADIUS + OFFSET);
        move_character(&world, bodies, standing, Vec3::Z * (WALL_AT_Z + 1.0))
    }

    /// A character that stands beside a wall closing in on it and walks at a second wall: the
    /// library adds the closing speed of the first.
    fn walk_at_wall_beside_closing_wall(bodies: Option<&RigidBodySet>) -> Vec3 {
        let mut world = weightless_world();
        fixed_wall_at_z(&mut world, WALL_AT_Z);
        let wall_half = Vec3::new(0.5, 5.0, 20.0);
        let touching_after_the_step = CAPSULE_RADIUS + OFFSET + wall_half.x;
        moving_kinematic(
            &mut world,
            Vec3::X * (touching_after_the_step + STEP_TRAVEL),
            wall_half,
            -Vec3::X * STEP_TRAVEL,
        );
        move_character(&world, bodies, Vec3::ZERO, Vec3::Z * (WALL_AT_Z + 1.0))
    }

    #[test]
    fn the_library_adds_the_tangential_velocity_of_a_kinematic_body_unless_its_body_set_is_empty() {
        let carried = walk_at_wall_over_deck(None);
        assert!(
            carried.x > CARRIED_AT_LEAST,
            "the library carried by {carried}"
        );

        let empty = RigidBodySet::new();
        let not_carried = walk_at_wall_over_deck(Some(&empty));
        assert!(
            not_carried.x.abs() < NOT_CARRIED_BELOW && not_carried.z > 0.0,
            "an empty body set still walked to the wall, carried by {not_carried}"
        );
    }

    #[test]
    fn the_library_adds_the_normal_velocity_of_a_kinematic_body_unless_its_body_set_is_empty() {
        let pushed = walk_at_wall_beside_closing_wall(None);
        assert!(
            pushed.x < -CARRIED_AT_LEAST,
            "the library pushed by {pushed}"
        );

        let empty = RigidBodySet::new();
        let not_pushed = walk_at_wall_beside_closing_wall(Some(&empty));
        assert!(
            not_pushed.x.abs() < NOT_CARRIED_BELOW && not_pushed.z > 0.0,
            "an empty body set still walked to the wall, pushed by {not_pushed}"
        );
    }

    fn overlapping_a_static_wall() -> (PhysicsWorld, Vec3, f32) {
        let mut world = weightless_world();
        let wall_face_x = 1.0;
        add_box(
            &mut world,
            RigidBodyBuilder::fixed(),
            Vec3::new(wall_face_x + 5.0, 0.0, 0.0),
            Vec3::new(5.0, 30.0, 30.0),
        );
        world.step();
        let overlap = 0.3;
        (
            world,
            Vec3::X * (wall_face_x - CAPSULE_RADIUS + overlap),
            overlap,
        )
    }

    #[test]
    fn depenetration_runs_at_zero_desired_and_not_from_1e_5() {
        let (world, inside, overlap) = overlapping_a_static_wall();

        let at_zero = move_character(&world, None, inside, Vec3::Z * ZERO_DESIRED);
        assert!(at_zero.x < -overlap, "pushed out by {at_zero}");

        let above_zero = move_character(&world, None, inside, Vec3::Z * ZERO_DESIRED * 2.0);
        assert!(
            above_zero.length() < NOT_CARRIED_BELOW,
            "moved by {above_zero}"
        );
    }

    /// The hits of a capsule at `at` against the scene's queries.
    fn hits(scene: &MoverScene, at: Vec3) -> usize {
        scene.queries(|queries| {
            queries
                .intersect_shape(Pose::from_translation(at), &Ball::new(0.1))
                .count()
        })
    }

    fn physics_with_bodies() -> (PhysicsContext, RigidBodyHandle, RigidBodyHandle) {
        let mut physics = PhysicsContext::new();
        physics.world.gravity = Vec3::ZERO;
        let deck = add_box(
            &mut physics.world,
            RigidBodyBuilder::kinematic_position_based(),
            Vec3::ZERO,
            Vec3::splat(0.5),
        );
        let neighbour = add_box(
            &mut physics.world,
            RigidBodyBuilder::kinematic_position_based(),
            Vec3::X * 5.0,
            Vec3::splat(0.5),
        );
        physics.world.step();
        (physics, deck, neighbour)
    }

    #[test]
    fn exclude_rigid_body_still_works_with_the_empty_set_and_leaves_neighbours_solid() {
        let (physics, deck, neighbour) = physics_with_bodies();
        let empty = RigidBodySet::new();
        let carried = MoverScene::carried(&physics, false, &empty, deck);
        let _ = neighbour;

        assert_eq!(
            hits(&carried, Vec3::ZERO),
            1,
            "the support is a collider of the scene"
        );
        let without_support = carried.without_support();
        assert_eq!(hits(&without_support, Vec3::ZERO), 0);
        assert_eq!(hits(&without_support, Vec3::X * 5.0), 1);
    }

    #[test]
    fn the_dynamic_predicate_excludes_what_the_flag_cannot_under_the_empty_set() {
        let mut physics = PhysicsContext::new();
        physics.world.gravity = Vec3::ZERO;
        add_box(
            &mut physics.world,
            RigidBodyBuilder::dynamic(),
            Vec3::ZERO,
            Vec3::splat(0.5),
        );
        physics.world.step();
        let empty = RigidBodySet::new();

        let mut flagged = physics
            .world
            .query_pipeline_with_filter(mover_scene_query_filter(false, false));
        assert_eq!(
            flagged
                .intersect_shape(Pose::IDENTITY, &Ball::new(0.1))
                .count(),
            0,
            "over the real set the flag excludes the dynamic body"
        );
        flagged.bodies = &empty;
        assert_eq!(
            flagged
                .intersect_shape(Pose::IDENTITY, &Ball::new(0.1))
                .count(),
            1,
            "over the empty set the flag lets it through"
        );

        let bodiless = MoverScene::carried(&physics, false, &empty, RigidBodyHandle::invalid());
        assert_eq!(hits(&bodiless, Vec3::ZERO), 0, "the predicate keeps it out");
    }

    /// A static collider and a kinematic body's collider of one reference, at x 0 and 3, and a
    /// static collider of another at x 6, attributed as a cell attributes them.
    fn two_references() -> (PhysicsContext, u128) {
        let occupied = pack_ref(0x0A_0001, 1);
        let other = pack_ref(0x0A_0002, 1);
        let mut physics = PhysicsContext::new();
        physics.world.gravity = Vec3::ZERO;
        physics.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5).user_data(occupied),
            None,
        );
        let part = physics
            .world
            .insert_body(RigidBodyBuilder::kinematic_position_based().translation(Vec3::X * 3.0));
        physics.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5).user_data(occupied),
            Some(part),
        );
        physics.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5)
                .translation(Vec3::X * 6.0)
                .user_data(other),
            None,
        );
        physics.world.step();
        (physics, occupied)
    }

    #[test]
    fn a_scene_exempting_a_reference_leaves_out_its_static_and_kinematic_colliders_only() {
        let (physics, occupied) = two_references();
        let empty = RigidBodySet::new();
        let some_body = physics.world.bodies.iter().next().unwrap().0;
        for scene in [
            MoverScene::library(&physics, false),
            MoverScene::carried(&physics, false, &empty, some_body),
        ] {
            let hits_along = |scene: &MoverScene| [0.0, 3.0, 6.0].map(|x| hits(scene, Vec3::X * x));

            assert_eq!(hits_along(&scene), [1, 1, 1]);
            assert_eq!(hits_along(&scene.exempting(Some(occupied))), [0, 0, 1]);
            assert_eq!(hits_along(&scene.exempting(None)), [1, 1, 1]);
        }
    }

    #[test]
    fn a_scene_reports_the_colliders_a_capsule_overlaps_and_can_leave_them_out() {
        let (physics, _) = two_references();
        let capsule = Capsule::new_y(0.5, 0.25);
        let at = |x: f32| Pose::from_translation(Vec3::X * x);
        let scene = MoverScene::library(&physics, false);

        let overlapped = scene.overlapping(&capsule, at(0.0));

        assert_eq!(overlapped.len(), 1);
        assert_eq!(scene.overlapping(&capsule, at(1.5)).len(), 0);
        assert_eq!(hits(&scene, Vec3::ZERO), 1);
        assert_eq!(
            hits(&scene.exempting_overlapped(&overlapped), Vec3::ZERO),
            0
        );
        assert_eq!(
            hits(&scene.exempting_overlapped(&overlapped), Vec3::X * 6.0),
            1,
            "a collider the capsule does not overlap stays in the scene"
        );
    }

    /// One collider of each kind a scene query meets, at `x` along the line.
    fn world_of_every_kind() -> PhysicsContext {
        let mut physics = PhysicsContext::new();
        physics.world.gravity = Vec3::ZERO;
        add_box(
            &mut physics.world,
            RigidBodyBuilder::fixed(),
            Vec3::X * 0.0,
            Vec3::splat(0.5),
        );
        add_box(
            &mut physics.world,
            RigidBodyBuilder::dynamic(),
            Vec3::X * 3.0,
            Vec3::splat(0.5),
        );
        add_box(
            &mut physics.world,
            RigidBodyBuilder::kinematic_position_based(),
            Vec3::X * 6.0,
            Vec3::splat(0.5),
        );
        KinematicMirror::new(&mut physics.world, Vec3::X * 9.0, &capsule());
        physics.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5)
                .translation(Vec3::X * 12.0)
                .collision_groups(InteractionGroups::new(
                    NPC_BODY_GROUP,
                    Group::ALL,
                    InteractionTestMode::And,
                )),
            None,
        );
        physics.world.step();
        physics
    }

    #[test]
    fn the_friction_off_scene_sees_what_the_library_scene_sees() {
        let physics = world_of_every_kind();
        let empty = RigidBodySet::new();
        let some_body = physics.world.bodies.iter().next().unwrap().0;
        for sees_npc_bodies in [false, true] {
            let library = MoverScene::library(&physics, sees_npc_bodies);
            let off = MoverScene::carried(&physics, sees_npc_bodies, &empty, some_body);
            for column in 0..=4 {
                let at = Vec3::X * (3.0 * column as f32);
                assert_eq!(
                    hits(&off, at),
                    hits(&library, at),
                    "column {column}, sees NPC bodies: {sees_npc_bodies}"
                );
            }
            let seen: usize = (0..=4)
                .map(|column| hits(&library, Vec3::X * (3.0 * column as f32)))
                .sum();
            assert_eq!(seen, if sees_npc_bodies { 3 } else { 2 });
        }
    }
}
