//! The rapier behaviour `PhysicsContext::settle_activated_bodies` relies on, pinned in plain
//! rapier with its default parameters (`length_unit` 1, contact recycling on). A failure here
//! means a rapier upgrade changed it: re-check the activation contact pass before adapting.

use rapier3d::prelude::*;

const BOX_HALF: f32 = 0.5;
/// Rapier's default `normalized_contact_recycle_distance` at `length_unit` 1: how far a body may
/// drift before a recycled pair gets a full contact update again.
const RECYCLE_DISTANCE: f32 = 0.05;
/// How far a box held by its floor contact may sink: rapier keeps a resting box within a few
/// millimetres, a fifth of the recycle distance a box without that contact falls through.
const HELD_TOLERANCE: f32 = RECYCLE_DISTANCE / 5.0;
const STEPS: usize = 30;

struct Scene {
    world: PhysicsWorld,
    body: RigidBodyHandle,
}

impl Scene {
    /// A box resting on a static floor, built awake or asleep, before any step.
    fn box_on_floor(asleep: bool) -> Self {
        let mut world = PhysicsWorld::new();
        world.insert_collider(
            ColliderBuilder::cuboid(10.0, 0.5, 10.0).translation(Vector::new(0.0, -0.5, 0.0)),
            None,
        );
        let body = world.insert_body(
            RigidBodyBuilder::dynamic()
                .translation(Vector::new(0.0, BOX_HALF, 0.0))
                .sleeping(asleep),
        );
        world.insert_collider(
            ColliderBuilder::cuboid(BOX_HALF, BOX_HALF, BOX_HALF),
            Some(body),
        );
        Self { world, body }
    }

    fn zero_time_step(&mut self) {
        let dt = self.world.integration_parameters.dt;
        self.world.integration_parameters.dt = 0.0;
        self.world.step();
        self.world.integration_parameters.dt = dt;
    }

    fn make_sleep_eligible(&mut self) {
        let activation = self.world.bodies[self.body].activation_mut();
        activation.time_since_can_sleep = activation.time_until_sleep;
    }

    fn box_y(&self) -> f32 {
        self.world.bodies[self.body].translation().y
    }

    fn lowest_y_over_steps(&mut self) -> f32 {
        let mut lowest = self.box_y();
        for _ in 0..STEPS {
            self.world.step();
            lowest = lowest.min(self.box_y());
        }
        lowest
    }
}

#[test]
fn a_box_asleep_at_its_first_contact_update_sinks_into_its_floor_once_woken() {
    let mut scene = Scene::box_on_floor(true);

    let lowest = scene.lowest_y_over_steps();

    assert!(
        lowest < BOX_HALF - RECYCLE_DISTANCE,
        "the box stayed on its floor (lowest y {lowest}): rapier no longer keeps the stale solver \
         hint of a pair first updated while its body slept. The engine's awake contact pass at \
         activation (`PhysicsContext::settle_activated_bodies`) can be reconsidered"
    );
}

#[test]
fn a_box_awake_at_a_zero_time_contact_update_does_not_move_and_keeps_its_floor_contact() {
    let mut scene = Scene::box_on_floor(false);

    scene.zero_time_step();
    assert_eq!(
        scene.box_y(),
        BOX_HALF,
        "a zero-time step integrates nothing"
    );
    let lowest = scene.lowest_y_over_steps();

    assert!(lowest > BOX_HALF - HELD_TOLERANCE, "{lowest}");
}

#[test]
fn a_sleep_eligible_box_sleeps_in_the_next_step_before_it_integrates() {
    let mut scene = Scene::box_on_floor(false);
    scene.zero_time_step();
    scene.make_sleep_eligible();

    scene.world.step();

    assert!(scene.world.bodies[scene.body].is_sleeping());
    assert_eq!(scene.box_y(), BOX_HALF);
}

#[test]
fn a_zero_time_step_resets_the_sleep_timer() {
    let mut scene = Scene::box_on_floor(false);
    scene.zero_time_step();
    scene.make_sleep_eligible();

    scene.zero_time_step();

    let activation = scene.world.bodies[scene.body].activation();
    assert_eq!(activation.time_since_can_sleep, 0.0);
}

#[test]
fn the_sleep_check_ignores_velocity_the_body_has_not_moved_by_yet() {
    let mut scene = Scene::box_on_floor(false);
    scene.zero_time_step();
    scene.make_sleep_eligible();
    scene.world.bodies[scene.body].set_linvel(Vector::new(5.0, 0.0, 0.0), false);

    scene.world.step();

    let body = &scene.world.bodies[scene.body];
    assert!(body.is_sleeping());
    assert_eq!(body.linvel(), Vector::ZERO);
    assert_eq!(body.translation().x, 0.0);
}

#[test]
fn a_box_rapier_put_to_sleep_keeps_its_floor_contact_when_woken() {
    let mut scene = Scene::box_on_floor(false);
    scene.zero_time_step();
    scene.make_sleep_eligible();
    scene.world.step();
    assert!(scene.world.bodies[scene.body].is_sleeping());

    scene.world.wake_up(scene.body, true);
    let lowest = scene.lowest_y_over_steps();

    assert!(lowest > BOX_HALF - HELD_TOLERANCE, "{lowest}");
}
