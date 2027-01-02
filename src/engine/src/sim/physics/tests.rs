#![allow(
    clippy::float_cmp,
    reason = "fixture values are exactly representable in f32"
)]
//! Deterministic whole-pipeline scenarios on the real physics context: fixed
//! 1/60 s ticks, real rapier, real shape bake, synthetic content.

use glam::{Quat, Vec3};
use serde_json::json;

use super::test_support::{
    GROUND_CELL, NEIGHBOUR_CELL, bake, box_shape, box_shape_posed, ground_batch, object_group,
    part_placement, part_placement_posed, placement, run_ticks, terrain_mut, wake_context,
};
use super::*;
use crate::footsteps::events::SurfaceMaterial;
use crate::sim::collision::{CellColliderBatch, PartLocal, PartShape, TerrainCollision};

const CRATE_PATH: &str = "meshes\\crate.glb";
const CRATE_REF: &str = "0A0001:Fallout4.esm";
const CRATE_HALF_EXTENT: f32 = 0.5;
const CRATE_MASS: f32 = 2.0;
const DROP_HEIGHT: f32 = 6.0;
/// Loose bound for a resting box on terrain: rapier's allowed penetration is 0.001 u/m * 7 u/m.
const REST_HEIGHT_TOLERANCE: f32 = 0.05;
const TEN_SECONDS: u32 = 600;

fn crate_at(height: f32) -> (CellColliderBatch, BakedCellColliders) {
    let mut batch = ground_batch();
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![placement(CRATE_REF, Vec3::new(100.0, height, -100.0))],
        true,
        Some(CRATE_MASS),
    ));
    let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    (batch, baked)
}

fn sleeping_context() -> PhysicsContext {
    let mut context = PhysicsContext::new();
    context.activation = ActivationMode::Sleep;
    context
}

fn context_with_crate(mut context: PhysicsContext, height: f32) -> PhysicsContext {
    let (batch, baked) = crate_at(height);
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    context.set_physics_center(GROUND_CELL, 2);
    context
}

fn the_crate(context: &PhysicsContext) -> &RigidBody {
    context
        .world
        .bodies
        .iter()
        .map(|(_, body)| body)
        .find(|body| body.is_dynamic() || body.is_fixed())
        .expect("the crate body")
}

fn crate_handle(context: &PhysicsContext) -> RigidBodyHandle {
    context
        .world
        .bodies
        .iter()
        .map(|(handle, _)| handle)
        .next()
        .expect("the crate body")
}

#[test]
fn a_dropped_crate_comes_to_rest_on_the_ground_and_falls_asleep() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, TEN_SECONDS);
    let body = the_crate(&context);
    assert!(body.is_sleeping(), "settled clutter must sleep");
    let rest = body.translation();
    assert!(
        (rest.y - CRATE_HALF_EXTENT).abs() < REST_HEIGHT_TOLERANCE,
        "rests on its underside at {} u",
        rest.y
    );
    assert!(
        (rest.x - 100.0).abs() < 0.1 && (rest.z + 100.0).abs() < 0.1,
        "fell straight down"
    );
}

#[test]
fn a_settled_world_skips_the_pipeline_and_publishes_no_poses() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, TEN_SECONDS);
    assert!(!context.needs_step());
    let mut poses = Vec::new();
    context.dynamic_poses(1.0, &mut poses);
    assert!(poses.is_empty());
}

#[test]
fn a_falling_crate_publishes_interpolated_poses() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, 10);
    let mut poses = Vec::new();
    context.dynamic_poses(1.0, &mut poses);
    assert_eq!(poses.len(), 1);
    assert_eq!(poses[0].entity, refr_entity_id(CRATE_REF));
    assert!(poses[0].translation.y < DROP_HEIGHT);
}

#[test]
fn a_crate_falls_under_the_documented_dynamic_gravity() {
    // Free fall for 0.25 s from rest: d = g t^2 / 2 less damping, which only slows it (0.2/s).
    let mut context = context_with_crate(wake_context(), 40.0);
    run_ticks(&mut context, 15);
    let fallen = 40.0 - the_crate(&context).translation().y;
    let ideal = 0.5 * GRAVITY_DYN * 0.25 * 0.25;
    assert!(
        fallen < ideal && fallen > ideal * 0.9,
        "fell {fallen} u, undamped {ideal} u"
    );
}

#[test]
fn the_back_solved_mass_equals_the_manifest_mass() {
    let context = context_with_crate(wake_context(), DROP_HEIGHT);
    assert!((the_crate(&context).mass() - CRATE_MASS).abs() < 1e-3);
}

#[test]
fn clutter_activates_asleep_in_sleep_mode_and_hangs_until_disturbed() {
    let mut context = context_with_crate(sleeping_context(), DROP_HEIGHT);
    run_ticks(&mut context, 60);
    assert!(the_crate(&context).is_sleeping());
    assert_eq!(the_crate(&context).translation().y, DROP_HEIGHT);
    assert!(!context.needs_step());
}

#[test]
fn a_shove_wakes_sleeping_clutter() {
    let mut context = context_with_crate(sleeping_context(), DROP_HEIGHT);
    let handle = crate_handle(&context);
    context.shove_body(handle, Vec3::new(1.0, 0.0, 0.0), None);
    run_ticks(&mut context, 30);
    assert!(
        the_crate(&context).translation().y < DROP_HEIGHT,
        "it started to fall"
    );
}

#[test]
fn a_shove_cannot_exceed_the_push_speed_cap() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, 1);
    let handle = crate_handle(&context);
    context.shove_body(handle, Vec3::new(1.0e9, 0.0, 0.0), None);
    let speed = context.world.bodies[handle].linvel().length();
    assert!(
        (speed - PLAYER_DRIVEN_MAX_LINVEL).abs() < 1e-2,
        "speed {speed}"
    );
}

#[test]
fn a_shove_below_the_cap_is_applied_in_full() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, 1);
    let handle = crate_handle(&context);
    let before = context.world.bodies[handle].linvel();
    context.shove_body(handle, Vec3::new(CRATE_MASS * 10.0, 0.0, 0.0), None);
    let velocity = context.world.bodies[handle].linvel() - before;
    assert!(
        velocity.abs_diff_eq(Vec3::new(10.0, 0.0, 0.0), 1e-3),
        "{velocity}"
    );
}

#[test]
fn a_frozen_body_outside_the_radius_ignores_shoves() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    context.set_physics_center((50, 50), 1);
    let handle = crate_handle(&context);
    context.shove_body(handle, Vec3::new(1000.0, 0.0, 0.0), None);
    assert_eq!(context.world.bodies[handle].linvel(), Vec3::ZERO);
    assert_eq!(context.active_dynamic_count(), 0);
    assert_eq!(context.dynamic_body_count(), 1);
}

#[test]
fn leaving_the_radius_freezes_the_body_in_place_and_returning_reactivates_it() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    run_ticks(&mut context, 10);
    context.set_physics_center((50, 50), 1);
    let frozen_at = the_crate(&context).translation();
    run_ticks(&mut context, 30);
    assert_eq!(the_crate(&context).translation(), frozen_at);
    context.set_physics_center(GROUND_CELL, 2);
    run_ticks(&mut context, 30);
    assert!(the_crate(&context).translation().y < frozen_at.y);
}

#[test]
fn removing_the_cell_despawns_the_crate_and_the_ground() {
    let mut context = context_with_crate(wake_context(), DROP_HEIGHT);
    context.remove_cell(GROUND_CELL);
    assert_eq!(context.dynamic_body_count(), 0);
    assert_eq!(context.world.bodies.len(), 0);
    assert_eq!(context.collider_count(), 0);
    assert!(!context.spawn_ready(GROUND_CELL));
}

#[test]
fn a_dynamic_placement_without_a_form_key_stays_a_static_collider() {
    let mut batch = ground_batch();
    let mut keyless = placement(CRATE_REF, Vec3::new(100.0, 1.0, -100.0));
    keyless.ref_key = None;
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![keyless],
        true,
        Some(CRATE_MASS),
    ));
    let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    context.fold();
    assert_eq!(context.dynamic_body_count(), 0);
    assert_eq!(context.collider_count(), 2, "terrain plus the static crate");
}

fn assert_non_finite_placement_is_skipped_and_stepping_survives(dynamic: bool) {
    let mut batch = ground_batch();
    let mut broken = placement(CRATE_REF, Vec3::new(100.0, 1.0, -100.0));
    broken.rotation = Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0);
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![broken],
        dynamic,
        Some(CRATE_MASS),
    ));
    let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    context.fold();
    assert_eq!(context.dynamic_body_count(), 0);
    assert_eq!(context.collider_count(), 1, "terrain only");
    for _ in 0..3 {
        context.step();
    }
}

/// Regression: a collider with a NaN pose (a degenerate REFR scale decomposes to a NaN rotation)
/// has a NaN broad-phase centre, which made parry's binned BVH build panic out of bounds.
#[test]
fn a_dynamic_placement_with_a_non_finite_pose_is_skipped() {
    assert_non_finite_placement_is_skipped_and_stepping_survives(true);
}

#[test]
fn a_static_placement_with_a_non_finite_pose_is_skipped() {
    assert_non_finite_placement_is_skipped_and_stepping_survives(false);
}

#[test]
fn a_second_placement_with_the_same_form_key_does_not_spawn_a_second_body() {
    let mut batch = ground_batch();
    let twice = vec![
        placement(CRATE_REF, Vec3::new(100.0, 1.0, -100.0)),
        placement(CRATE_REF, Vec3::new(110.0, 1.0, -100.0)),
    ];
    batch
        .objects
        .push(object_group(CRATE_PATH, twice, true, Some(CRATE_MASS)));
    let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    assert_eq!(context.dynamic_body_count(), 1);
}

const WEAPON_REF: &str = "0B0001:Fallout4.esm";
const RECEIVER_PATH: &str = "meshes\\weapons\\receiver.glb";
const GRIP_PATH: &str = "meshes\\weapons\\grip.glb";
const RECEIVER_MASS: f32 = 2.0;
const GRIP_MASS: f32 = 3.0;
const GRIP_OFFSET: Vec3 = Vec3::new(4.0, 0.0, 0.0);

fn weapon_shapes() -> Vec<(&'static str, Vec<PartShape>)> {
    vec![
        (RECEIVER_PATH, vec![box_shape(CRATE_HALF_EXTENT)]),
        (GRIP_PATH, vec![box_shape(CRATE_HALF_EXTENT)]),
    ]
}

/// A weapon REFR whose receiver and grip are separate colliding meshes; the
/// grip group is listed first to show the order does not matter.
fn weapon_batch(scale: f32, grip_dynamic: bool) -> CellColliderBatch {
    let at = Vec3::new(100.0, 1.0, -100.0);
    let scaled = |placement: Placement| Placement { scale, ..placement };
    let mut batch = ground_batch();
    batch.objects.push(object_group(
        GRIP_PATH,
        vec![scaled(part_placement(WEAPON_REF, at, GRIP_OFFSET))],
        grip_dynamic,
        Some(GRIP_MASS),
    ));
    batch.objects.push(object_group(
        RECEIVER_PATH,
        vec![scaled(part_placement(WEAPON_REF, at, Vec3::ZERO))],
        true,
        Some(RECEIVER_MASS),
    ));
    batch
}

fn weapon_context(batch: &CellColliderBatch) -> PhysicsContext {
    let baked = bake(batch, &weapon_shapes());
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, batch, Some(&baked));
    context
}

fn body_collider_offsets(context: &PhysicsContext) -> Vec<Vec3> {
    let (_, body) = context.world.bodies.iter().next().expect("the weapon body");
    let mut offsets: Vec<Vec3> = body
        .colliders()
        .iter()
        .map(|handle| {
            context.world.colliders[*handle]
                .position_wrt_parent()
                .unwrap()
                .translation
        })
        .collect();
    offsets.sort_by(|a, b| a.x.total_cmp(&b.x));
    offsets
}

#[test]
fn the_parts_of_a_weapon_form_one_body_with_the_summed_mass() {
    let context = weapon_context(&weapon_batch(1.0, true));
    assert_eq!(context.dynamic_body_count(), 1);
    let body = the_crate(&context);
    assert_eq!(body.colliders().len(), 2);
    assert!((body.mass() - (RECEIVER_MASS + GRIP_MASS)).abs() < 1e-3);
}

#[test]
fn part_colliders_sit_at_their_offset_scaled_by_the_refr() {
    let context = weapon_context(&weapon_batch(2.0, true));
    let offsets = body_collider_offsets(&context);
    assert_eq!(offsets.len(), 2);
    assert!(offsets[0].length() < 1e-5);
    assert!((offsets[1] - GRIP_OFFSET * 2.0).length() < 1e-5);
}

#[test]
fn a_part_without_its_own_dynamic_flag_still_joins_the_weapon_body() {
    let context = weapon_context(&weapon_batch(1.0, false));
    assert_eq!(context.dynamic_body_count(), 1);
    assert_eq!(the_crate(&context).colliders().len(), 2);
}

#[test]
fn a_plain_placement_sharing_a_weapon_form_key_is_still_a_duplicate() {
    let mut batch = weapon_batch(1.0, true);
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![placement(WEAPON_REF, Vec3::new(120.0, 1.0, -100.0))],
        true,
        Some(CRATE_MASS),
    ));
    let mut shapes = weapon_shapes();
    shapes.push((CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)]));
    let baked = bake(&batch, &shapes);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    assert_eq!(context.dynamic_body_count(), 1);
    assert_eq!(the_crate(&context).colliders().len(), 2);
}

#[test]
fn a_weapon_without_any_dynamic_part_is_static_at_the_part_offsets() {
    let mut batch = weapon_batch(1.0, false);
    batch.objects[1].dynamic = false;
    let mut context = weapon_context(&batch);
    context.step();
    assert_eq!(context.dynamic_body_count(), 0);
    let hit = context.raycast_down(Vec3::new(100.0 + GRIP_OFFSET.x, 10.0, -100.0), 20.0);
    assert!(
        hit.is_some_and(|height| (height - 1.5).abs() < 1e-3),
        "{hit:?}"
    );
}

#[test]
fn a_plain_body_created_first_does_not_take_in_a_weapon_part_of_the_same_form_key() {
    let at = Vec3::new(100.0, 1.0, -100.0);
    let mut batch = ground_batch();
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![placement(WEAPON_REF, at)],
        true,
        Some(CRATE_MASS),
    ));
    batch.objects.push(object_group(
        GRIP_PATH,
        vec![part_placement(WEAPON_REF, at, GRIP_OFFSET)],
        true,
        Some(GRIP_MASS),
    ));
    let mut shapes = weapon_shapes();
    shapes.push((CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)]));
    let baked = bake(&batch, &shapes);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    assert_eq!(context.dynamic_body_count(), 1);
    assert_eq!(the_crate(&context).colliders().len(), 1);
    assert!((the_crate(&context).mass() - CRATE_MASS).abs() < 1e-3);
}

fn quarter_turn_about_y() -> Quat {
    Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
}

fn assert_same_rotation(actual: Quat, expected: Quat) {
    assert!(
        actual.dot(expected).abs() > 1.0 - 1e-5,
        "{actual:?} != {expected:?}"
    );
}

fn posed_part_batch(
    grip_dynamic: bool,
) -> (CellColliderBatch, Vec<(&'static str, Vec<PartShape>)>) {
    let at = Vec3::new(100.0, 1.0, -100.0);
    let part = PartLocal {
        translation: GRIP_OFFSET,
        rotation: quarter_turn_about_y(),
    };
    let mut batch = ground_batch();
    batch.objects.push(object_group(
        GRIP_PATH,
        vec![part_placement_posed(WEAPON_REF, at, part)],
        grip_dynamic,
        Some(GRIP_MASS),
    ));
    let shapes = vec![(
        GRIP_PATH,
        vec![box_shape_posed(
            CRATE_HALF_EXTENT,
            Vec3::new(0.5, 0.0, 0.0),
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        )],
    )];
    (batch, shapes)
}

fn expected_collider_pose() -> (Vec3, Quat) {
    let part_rotation = quarter_turn_about_y();
    (
        GRIP_OFFSET + part_rotation * Vec3::new(0.5, 0.0, 0.0),
        part_rotation * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
    )
}

#[test]
fn a_dynamic_part_collider_pose_is_the_part_pose_times_the_shape_pose() {
    let (batch, shapes) = posed_part_batch(true);
    let baked = bake(&batch, &shapes);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    let (_, body) = context.world.bodies.iter().next().expect("the weapon body");
    let handle = body.colliders()[0];
    let pose = context.world.colliders[handle]
        .position_wrt_parent()
        .unwrap();
    let (translation, rotation) = expected_collider_pose();
    assert!((pose.translation - translation).length() < 1e-4, "{pose:?}");
    assert_same_rotation(pose.rotation, rotation);
}

#[test]
fn a_static_part_collider_pose_is_refr_times_part_times_the_shape_pose() {
    let (batch, shapes) = posed_part_batch(false);
    let baked = bake(&batch, &shapes);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    let world_pose = context
        .world
        .colliders
        .iter()
        .filter(|(_, collider)| collider.parent().is_none())
        .map(|(_, collider)| *collider.position())
        .find(|pose| (pose.translation.x - 100.0).abs() < 50.0 && pose.translation.y > 0.5)
        .expect("the static part collider");
    let (translation, rotation) = expected_collider_pose();
    let expected = Vec3::new(100.0, 1.0, -100.0) + translation;
    assert!(
        (world_pose.translation - expected).length() < 1e-4,
        "{world_pose:?}"
    );
    assert_same_rotation(world_pose.rotation, rotation);
}

#[test]
fn a_compound_body_created_by_a_static_part_takes_the_water_of_the_dynamic_part() {
    let at = Vec3::new(100.0, 1.0, -100.0);
    let water = Arc::new(WaterBodyProps {
        layer: 7,
        part: 0,
        materials: vec![(1, 1)],
    });
    let mut batch = ground_batch();
    let mut receiver = object_group(
        RECEIVER_PATH,
        vec![part_placement(WEAPON_REF, at, Vec3::ZERO)],
        true,
        Some(RECEIVER_MASS),
    );
    receiver.water = Some(Arc::clone(&water));
    batch.objects.push(receiver);
    batch.objects.push(object_group(
        GRIP_PATH,
        vec![part_placement(WEAPON_REF, at, GRIP_OFFSET)],
        false,
        None,
    ));
    let baked = bake(&batch, &[(GRIP_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    assert_eq!(context.dynamic_body_count(), 1);
    let body = context.dyn_bodies.get(&refr_entity_id(WEAPON_REF)).unwrap();
    assert_eq!(body.water_props.as_deref(), Some(&*water));
}

#[test]
fn a_joint_part_of_a_static_weapon_part_rides_a_body_at_the_part_pose() {
    let at = Vec3::new(100.0, 1.0, -100.0);
    let mut batch = ground_batch();
    batch.objects.push(object_group(
        GRIP_PATH,
        vec![part_placement(WEAPON_REF, at, GRIP_OFFSET)],
        false,
        None,
    ));
    let mut hinged = box_shape(CRATE_HALF_EXTENT);
    hinged.joint = Some(0);
    let baked = bake(&batch, &[(GRIP_PATH, vec![hinged])]);
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, Some(&baked));
    let body = context
        .world
        .bodies
        .iter()
        .map(|(_, body)| body)
        .find(|body| body.is_kinematic())
        .expect("the joint body");
    assert!((body.translation() - (at + GRIP_OFFSET)).length() < 1e-4);
}

#[test]
fn a_static_world_needs_no_steps_once_its_colliders_are_folded() {
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    assert!(
        context.needs_step(),
        "new colliders must reach the broad phase"
    );
    context.step();
    assert!(!context.needs_step());
}

#[test]
fn a_cell_whose_terrain_lacks_samples_gets_no_ground_and_does_not_panic() {
    let mut batch = ground_batch();
    terrain_mut(&mut batch).heights = vec![0.0; 3].into();
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, None);
    context.fold();
    assert!(!context.spawn_ready(GROUND_CELL));
    assert!(context.terrain_colliders.is_empty());
}

#[test]
fn a_cell_whose_terrain_has_a_non_finite_height_gets_no_ground_and_does_not_panic() {
    let mut batch = ground_batch();
    let mut heights = terrain_mut(&mut batch).heights.to_vec();
    heights[100] = f32::NAN;
    terrain_mut(&mut batch).heights = heights.into();
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &batch, None);
    context.fold();
    assert!(!context.spawn_ready(GROUND_CELL));
    assert!(context.terrain_colliders.is_empty());
}

#[test]
fn a_cell_gets_ground_that_goes_with_the_cell() {
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    context.fold();

    assert!(context.spawn_ready(GROUND_CELL));
    assert_eq!(context.terrain_colliders.len(), 1);
    let ground = context.raycast_down(Vec3::new(100.0, 50.0, -100.0), 100.0);
    assert!(ground.is_some_and(|y| y.abs() < 1e-3), "{ground:?}");
    assert!(matches!(
        context.ground_surface(Vec3::new(100.0, 50.0, -100.0), 100.0),
        SurfaceMaterial::Terrain { .. }
    ));

    context.remove_cell(GROUND_CELL);
    context.fold();
    assert!(context.terrain_colliders.is_empty());
    assert_eq!(context.collider_count(), 0);
    assert!(
        context
            .raycast_down(Vec3::new(100.0, 50.0, -100.0), 100.0)
            .is_none()
    );
}

#[test]
fn neighbouring_cells_share_one_terrain_collider_until_their_last_cell_goes() {
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    context.add_cell((1, 0), &ground_batch(), None);
    context.fold();
    assert_eq!(context.terrain_colliders.len(), 1);

    context.remove_cell(GROUND_CELL);
    context.fold();
    assert_eq!(context.terrain_colliders.len(), 1);
    assert!(context.spawn_ready((1, 0)));
    assert!(!context.spawn_ready(GROUND_CELL));

    context.remove_cell((1, 0));
    context.fold();
    assert!(context.terrain_colliders.is_empty());
    assert_eq!(context.collider_count(), 0);
}

#[test]
fn removing_the_cell_under_a_sleeping_body_wakes_it_so_it_falls_with_the_ground() {
    let mut batch = CellColliderBatch::default();
    batch.objects.push(object_group(
        CRATE_PATH,
        vec![placement(
            CRATE_REF,
            Vec3::new(100.0, CRATE_HALF_EXTENT, -400.0),
        )],
        true,
        Some(CRATE_MASS),
    ));
    let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
    let mut context = sleeping_context();
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    context.add_cell(NEIGHBOUR_CELL, &batch, Some(&baked));
    context.set_physics_center(NEIGHBOUR_CELL, 1);
    run_ticks(&mut context, 60);
    assert!(the_crate(&context).is_sleeping());

    context.remove_cell(GROUND_CELL);
    run_ticks(&mut context, 60);

    assert!(the_crate(&context).translation().y < CRATE_HALF_EXTENT - 1.0);
}

const FAR_CELL: CellGrid = (5, 5);

fn sleeping_crate_on_ground() -> PhysicsContext {
    let mut context = context_with_crate(sleeping_context(), CRATE_HALF_EXTENT);
    run_ticks(&mut context, 60);
    assert!(the_crate(&context).is_sleeping());
    context
}

#[test]
fn a_body_asleep_on_terrain_stays_asleep_while_an_unrelated_far_cell_loads_and_unloads() {
    let mut context = sleeping_crate_on_ground();

    context.add_cell(FAR_CELL, &ground_batch(), None);
    context.fold();
    run_ticks(&mut context, 10);
    assert!(the_crate(&context).is_sleeping(), "woken by the load");

    context.remove_cell(FAR_CELL);
    context.fold();
    run_ticks(&mut context, 10);
    assert!(the_crate(&context).is_sleeping(), "woken by the unload");
}

#[test]
fn a_body_asleep_on_a_group_that_grows_is_woken_and_stays_supported() {
    let mut context = sleeping_crate_on_ground();

    context.add_cell((1, 0), &ground_batch(), None);
    context.fold();
    assert!(!the_crate(&context).is_sleeping(), "the new shape wakes it");
    run_ticks(&mut context, 30);

    let rest = the_crate(&context).translation().y;
    assert!(
        (rest - CRATE_HALF_EXTENT).abs() < REST_HEIGHT_TOLERANCE,
        "rests at {rest} u"
    );
}

#[test]
fn spawn_readiness_follows_the_installed_ground_of_the_cell() {
    let mut context = wake_context();
    assert!(!context.spawn_ready(GROUND_CELL));
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    assert!(context.spawn_ready(GROUND_CELL));
    assert!(!context.spawn_ready(NEIGHBOUR_CELL));
    context.set_interior_mode(true);
    assert!(
        context.spawn_ready((99, 99)),
        "interior mode only asks for an installed cell"
    );
}

#[test]
fn a_cell_without_terrain_is_ready_once_installed() {
    let mut context = wake_context();
    let landless = CellColliderBatch {
        terrain: TerrainCollision::Absent,
        objects: Vec::new(),
        primitives: Vec::new(),
    };
    context.add_cell(GROUND_CELL, &landless, None);
    assert!(context.spawn_ready(GROUND_CELL));
    assert!(!context.spawn_ready(NEIGHBOUR_CELL));
}

#[test]
fn a_cell_whose_terrain_failed_to_build_is_never_ready() {
    let mut context = wake_context();
    let failed = CellColliderBatch {
        terrain: TerrainCollision::Failed,
        objects: Vec::new(),
        primitives: Vec::new(),
    };
    context.add_cell(GROUND_CELL, &failed, None);
    assert!(!context.spawn_ready(GROUND_CELL));
}

#[test]
fn removing_a_cell_withdraws_its_readiness() {
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &CellColliderBatch::default(), None);
    context.remove_cell(GROUND_CELL);
    assert!(!context.spawn_ready(GROUND_CELL));
}

#[test]
fn interior_readiness_needs_an_installed_cell_but_ignores_the_grid() {
    let mut context = wake_context();
    context.set_interior_mode(true);
    assert!(!context.spawn_ready((99, 99)));
    context.add_cell(GROUND_CELL, &CellColliderBatch::default(), None);
    assert!(context.spawn_ready((99, 99)));
}

#[test]
fn a_ray_straight_down_finds_the_ground_height() {
    let mut context = wake_context();
    context.add_cell(GROUND_CELL, &ground_batch(), None);
    context.step();
    let ground_y = context
        .raycast_down(Vec3::new(100.0, 25.0, -100.0), 1000.0)
        .unwrap();
    assert!(
        ground_y.abs() < 1e-3,
        "the ground is at height 0, got {ground_y}"
    );
    assert!(
        context
            .raycast_down(Vec3::new(100.0, 25.0, 5000.0), 1000.0)
            .is_none()
    );
}

#[test]
fn rays_report_the_mesh_and_form_key_of_the_collider_they_hit() {
    let mut context = context_with_crate(wake_context(), 1.0);
    context.step();
    let hit = context
        .ray_attribution(Vec3::new(100.0, 10.0, -100.0), Vec3::NEG_Y, 100.0)
        .unwrap();
    assert_eq!(hit.mesh_path, CRATE_PATH);
    assert_eq!(hit.ref_id.as_deref(), Some(CRATE_REF));
    assert!((hit.dist - 8.5).abs() < 0.05, "dist {}", hit.dist);
    let terrain = context
        .ray_attribution(Vec3::new(300.0, 10.0, -300.0), Vec3::NEG_Y, 100.0)
        .unwrap();
    assert_eq!(terrain.mesh_path, "terrain");
    assert!(terrain.ref_id.is_none());
}

mod ragdoll {
    use std::path::Path;

    use super::*;
    use crate::sim::EntityId;
    use crate::sim::ragdoll::{MOVED_ROTATION, MOVED_TRANSLATION, RagdollPoses};

    const SKELETON_PATH: &str = "meshes\\skeleton.glb";
    const SKELETON_REF: &str = "0B0001:Fallout4.esm";
    const SKELETON_AT: Vec3 = Vec3::new(100.0, 0.0, -500.0);
    const BONE_COUNT: usize = 3;
    const BONE_RADIUS: f32 = 0.5;
    const TWIST_LIMIT: f32 = 0.5;
    const PLANE_LIMIT: f32 = 0.5;
    const CONE_LIMIT: f32 = 0.8;
    /// The joints are soft springs (30 Hz): measured overshoot is under 0.05 rad.
    const LIMIT_SLACK: f32 = 0.1;
    /// Anchors of two bones joined at a pivot drift apart through that softness (measured peak 0.094 u).
    const ANCHOR_SLACK: f32 = 0.15;

    fn frame(x: f32, y: f32, z: f32) -> serde_json::Value {
        json!({ "t": [x, y, z], "r": [0.0, 0.0, 0.0, 1.0] })
    }

    fn bone(
        node: &str,
        y: f32,
        node_parent: Option<usize>,
        water: Option<&serde_json::Value>,
    ) -> serde_json::Value {
        let mut bone = json!({
            "node": node, "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
            "rest": frame(0.0, y, 0.0),
            "shapes": [{ "type": "sphere", "radius": BONE_RADIUS }],
            "node_parent": node_parent,
        });
        if let Some(water) = water {
            bone["water"] = water.clone();
        }
        bone
    }

    fn joint(child: usize, parent: usize) -> serde_json::Value {
        json!({
            "type": "ragdoll", "child": child, "parent": parent,
            "frame_child": frame(0.0, -0.5, 0.0), "frame_parent": frame(0.0, 0.5, 0.0),
            "twist": [-TWIST_LIMIT, TWIST_LIMIT], "plane": [-PLANE_LIMIT, PLANE_LIMIT],
            "cone": CONE_LIMIT, "friction": 0.0,
        })
    }

    fn chain_sidecar(water: Option<&serde_json::Value>) -> serde_json::Value {
        json!({
            "version": 2,
            "bodies": [
                bone("Pelvis", 3.0, None, water),
                bone("Spine", 4.0, Some(0), water),
                bone("Head", 5.0, Some(1), water),
            ],
            "constraints": [joint(1, 0), joint(2, 1)],
        })
    }

    fn write_sidecar(dir: &Path, sidecar: &serde_json::Value) -> String {
        let path = dir.join("skeleton.col.json");
        std::fs::write(&path, serde_json::to_vec(sidecar).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    struct Scene {
        context: PhysicsContext,
        batch: CellColliderBatch,
        baked: BakedCellColliders,
        entity: EntityId,
        _dir: tempfile::TempDir,
    }

    impl Scene {
        fn new(with_ground: bool) -> Self {
            Self::placed(with_ground, None, SKELETON_AT)
        }

        /// Every bone carries `water` as its sidecar `water` object (none when `None`).
        fn with_bone_water(with_ground: bool, water: Option<&serde_json::Value>) -> Self {
            Self::placed(with_ground, water, SKELETON_AT)
        }

        fn placed(with_ground: bool, water: Option<&serde_json::Value>, at: Vec3) -> Self {
            Self::placed_in(wake_context(), with_ground, &chain_sidecar(water), at)
        }

        fn with_sidecar(with_ground: bool, sidecar: &serde_json::Value) -> Self {
            Self::placed_in(wake_context(), with_ground, sidecar, SKELETON_AT)
        }

        /// As [`Self::placed`] with the ragdoll `sidecar`, in a `context` that may hold other
        /// bodies already.
        fn placed_in(
            mut context: PhysicsContext,
            with_ground: bool,
            sidecar: &serde_json::Value,
            at: Vec3,
        ) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let sidecar = write_sidecar(dir.path(), sidecar);
            let mut batch = CellColliderBatch::default();
            if with_ground {
                batch.terrain = ground_batch().terrain;
            }
            let mut group = object_group(
                SKELETON_PATH,
                vec![placement(SKELETON_REF, at)],
                true,
                Some(6.0),
            );
            group.ragdoll_sidecar = Some(sidecar);
            batch.objects.push(group);
            let baked = bake(&batch, &[(SKELETON_PATH, vec![box_shape(1.0)])]);
            context.add_cell(NEIGHBOUR_CELL, &batch, Some(&baked));
            context.set_physics_center(NEIGHBOUR_CELL, 1);
            Self {
                context,
                batch,
                baked,
                entity: refr_entity_id(SKELETON_REF),
                _dir: dir,
            }
        }

        fn folded(with_ground: bool) -> Self {
            let mut scene = Self::new(with_ground);
            run_ticks(&mut scene.context, 10);
            scene
        }

        fn bones(&self) -> Vec<&RigidBody> {
            self.context
                .world
                .bodies
                .iter()
                .map(|(_, body)| body)
                .filter(|body| body.user_data == u128::from(self.entity.0))
                .collect()
        }

        fn positions(&self) -> Vec<Vec3> {
            self.bones().iter().map(|body| body.translation()).collect()
        }

        fn is_asleep(&self) -> bool {
            self.bones().iter().all(|body| body.is_sleeping())
        }
    }

    /// Respawned bodies reuse freed arena slots, so their iteration order is not spec order.
    fn sorted_by_height(mut positions: Vec<Vec3>) -> Vec<Vec3> {
        positions.sort_by(|a, b| a.y.total_cmp(&b.y));
        positions
    }

    fn twist_angle(relative: Quat) -> f32 {
        2.0 * relative.x.atan2(relative.w)
    }

    fn assert_within_joint_limits(parent: &RigidBody, child: &RigidBody, tick: u32) {
        let relative = parent.rotation().inverse() * child.rotation();
        let twist = twist_angle(relative);
        let axis = relative * Vec3::X;
        let tilt_toward_y = axis.y.atan2(axis.x);
        let tilt_toward_z = axis.z.atan2(axis.x);
        assert!(
            twist.abs() <= TWIST_LIMIT + LIMIT_SLACK,
            "tick {tick}: twist {twist}"
        );
        assert!(
            tilt_toward_y.abs() <= PLANE_LIMIT + LIMIT_SLACK,
            "tick {tick}: plane {tilt_toward_y}"
        );
        assert!(
            tilt_toward_z.abs() <= CONE_LIMIT + LIMIT_SLACK,
            "tick {tick}: cone {tilt_toward_z}"
        );
    }

    fn assert_joint_pivots_meet(parent: &RigidBody, child: &RigidBody, tick: u32) {
        let parent_pivot = parent.position() * Vec3::new(0.0, 0.5, 0.0);
        let child_pivot = child.position() * Vec3::new(0.0, -0.5, 0.0);
        let error = parent_pivot.distance(child_pivot);
        assert!(error <= ANCHOR_SLACK, "tick {tick}: pivots {error} u apart");
    }

    const LEAF_SPACING: f32 = 1.0;
    const ANCHOR_HEIGHT: f32 = 4.0;
    const LEAF_HEIGHT: f32 = 3.0;
    const LEAF_PUSH: Vec3 = Vec3::new(0.0, 0.0, 6.0);

    /// A pushed leaf swings like a pendulum whose arm is its distance below the hinge; one full period
    /// of it, in ticks, so the run sees the leaf out and back.
    fn swing_ticks() -> u32 {
        let arm = ANCHOR_HEIGHT - LEAF_HEIGHT;
        let period = std::f32::consts::TAU * (arm / GRAVITY_DYN).sqrt();
        (period / FIXED_DT).ceil() as u32
    }

    /// A fixed anchor with a leaf hanging from each side on a plain hinge about the world X axis.
    fn two_leaves_on_plain_hinges() -> serde_json::Value {
        let leaf = |node: &str, x: f32| {
            json!({
                "node": node, "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
                "rest": frame(x, LEAF_HEIGHT, 0.0), "node_parent": 0,
                "shapes": [{ "type": "sphere", "radius": BONE_RADIUS }],
            })
        };
        let hinge = |child: usize, x: f32| {
            json!({
                "type": "hinge", "child": child, "parent": 0,
                "frame_parent": frame(x, 0.0, 0.0), "frame_child": frame(0.0, 1.0, 0.0),
            })
        };
        let anchor = json!({
            "node": "Anchor", "mass": 0.0, "anchor": true, "damping": [0.0, 0.0],
            "rest": frame(0.0, ANCHOR_HEIGHT, 0.0), "node_parent": null,
            "shapes": [{ "type": "sphere", "radius": BONE_RADIUS }],
        });
        json!({
            "version": 2,
            "bodies": [anchor, leaf("LeafA", -LEAF_SPACING), leaf("LeafB", LEAF_SPACING)],
            "constraints": [hinge(1, -LEAF_SPACING), hinge(2, LEAF_SPACING)],
        })
    }

    #[test]
    fn sleeping_hinges_are_observed_individually_without_changing_bodies() {
        let mut scene = Scene::with_sidecar(false, &two_leaves_on_plain_hinges());
        scene.context.fold();
        run_ticks(&mut scene.context, 10);
        assert!(scene.is_asleep());
        let before: Vec<_> = scene
            .context
            .world
            .bodies
            .iter()
            .map(|(_, body)| {
                (
                    *body.position(),
                    body.linvel(),
                    body.angvel(),
                    body.is_sleeping(),
                )
            })
            .collect();
        let lines = scene.context.hinge_diagnostic_lines(7);
        assert_eq!(lines.len(), 2);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("step=7") && line.contains("joint=0 bone=\"LeafA\""))
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("step=7") && line.contains("joint=1 bone=\"LeafB\""))
        );
        let after: Vec<_> = scene
            .context
            .world
            .bodies
            .iter()
            .map(|(_, body)| {
                (
                    *body.position(),
                    body.linvel(),
                    body.angvel(),
                    body.is_sleeping(),
                )
            })
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn a_live_leaf_collider_is_attributed_to_its_reference_and_bone() {
        let mut scene = Scene::with_sidecar(false, &two_leaves_on_plain_hinges());
        run_ticks(&mut scene.context, 10);
        let leaf = body_handle_at(&scene, -LEAF_SPACING, LEAF_HEIGHT);
        let handle = scene.context.world.bodies[leaf].colliders()[0];
        let collider = &scene.context.world.colliders[handle];
        let (reference, bone) = scene.context.contact_identity(collider);
        assert_eq!(reference.as_deref(), Some(SKELETON_REF));
        assert_eq!(bone.as_deref(), Some("LeafA"));
    }

    #[test]
    fn restored_leaf_keeps_its_angle_relative_to_baked_rest() {
        let mut scene = Scene::with_sidecar(false, &two_leaves_on_plain_hinges());
        run_ticks(&mut scene.context, 10);
        let leaf = body_handle_at(&scene, -LEAF_SPACING, LEAF_HEIGHT);
        scene.context.world.wake_up_all(true);
        scene.context.shove_body(leaf, LEAF_PUSH, None);
        run_ticks(&mut scene.context, 10);
        let before = scene.context.hinge_diagnostic_lines(1);
        let line = before
            .iter()
            .find(|line| line.contains("joint=0 "))
            .unwrap();
        let angle: f32 = line
            .split("angle_deg=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(angle.abs() > 0.1);
        scene.context.remove_cell(NEIGHBOUR_CELL);
        scene
            .context
            .add_cell(NEIGHBOUR_CELL, &scene.batch, Some(&scene.baked));
        let after = scene.context.hinge_diagnostic_lines(1);
        assert!(after.contains(line));
    }

    fn authored_place(x: f32, y: f32) -> Vec3 {
        Vec3::new(SKELETON_AT.x + x, y, SKELETON_AT.z)
    }

    /// The body nearest to where the sidecar rests it (the anchor carries no entity tag); the bodies
    /// are `LEAF_SPACING` apart and the joints sag by far less than `ANCHOR_SLACK`.
    fn body_handle_at(scene: &Scene, x: f32, y: f32) -> RigidBodyHandle {
        let at = authored_place(x, y);
        let (handle, distance) = scene
            .context
            .world
            .bodies
            .iter()
            .map(|(handle, body)| (handle, body.translation().distance(at)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("the scene has bodies");
        assert!(
            distance <= ANCHOR_SLACK,
            "no body within {ANCHOR_SLACK} of {at}"
        );
        handle
    }

    /// How far `rotation` is from the identity in the measure of `ragdoll::has_moved`.
    fn rotation_moved(rotation: Quat) -> f32 {
        1.0 - rotation.dot(Quat::IDENTITY).abs()
    }

    /// The part of `rotation` that is not a turn about X, in the same measure.
    fn swing_away_from_x(rotation: Quat) -> f32 {
        let about_x = Quat::from_xyzw(rotation.x, 0.0, 0.0, rotation.w);
        let twist = if about_x.length_squared() > 0.0 {
            about_x.normalize()
        } else {
            Quat::IDENTITY
        };
        rotation_moved(rotation * twist.inverse())
    }

    #[test]
    fn a_pushed_leaf_turns_about_its_plain_hinge_axis_and_nothing_else_moves() {
        let mut scene = Scene::with_sidecar(false, &two_leaves_on_plain_hinges());
        run_ticks(&mut scene.context, 10);
        let anchor = body_handle_at(&scene, 0.0, ANCHOR_HEIGHT);
        let leaf_a = body_handle_at(&scene, -LEAF_SPACING, LEAF_HEIGHT);
        let leaf_b = body_handle_at(&scene, LEAF_SPACING, LEAF_HEIGHT);
        let leaf_b_at = authored_place(LEAF_SPACING, LEAF_HEIGHT);
        let anchor_start = scene.context.world.bodies[anchor].translation();
        scene.context.world.wake_up_all(true);
        scene.context.shove_body(leaf_a, LEAF_PUSH, None);

        let (mut turn, mut swing) = (0.0_f32, 0.0_f32);
        let (mut leaf_b_turn, mut leaf_b_shift) = (0.0_f32, 0.0_f32);
        for tick in 0..swing_ticks() {
            run_ticks(&mut scene.context, 1);
            let bodies = &scene.context.world.bodies;
            let rotation = *bodies[leaf_a].rotation();
            turn = turn.max(rotation_moved(rotation));
            swing = swing.max(swing_away_from_x(rotation));
            leaf_b_turn = leaf_b_turn.max(rotation_moved(*bodies[leaf_b].rotation()));
            leaf_b_shift = leaf_b_shift.max(bodies[leaf_b].translation().distance(leaf_b_at));
            for (leaf, x) in [(leaf_a, -LEAF_SPACING), (leaf_b, LEAF_SPACING)] {
                let parent_pivot = bodies[anchor].position() * Vec3::new(x, 0.0, 0.0);
                let child_pivot = bodies[leaf].position() * Vec3::new(0.0, 1.0, 0.0);
                let error = parent_pivot.distance(child_pivot);
                assert!(error <= ANCHOR_SLACK, "tick {tick}: pivots {error} u apart");
            }
        }
        let bodies = &scene.context.world.bodies;
        assert!(bodies[anchor].is_fixed());
        assert_eq!(bodies[anchor].translation(), anchor_start);
        assert!(turn > MOVED_ROTATION, "the pushed leaf turned {turn}");
        assert!(
            swing <= MOVED_ROTATION,
            "the pushed leaf left its hinge axis by {swing}"
        );
        assert!(
            leaf_b_turn <= MOVED_ROTATION,
            "the other leaf turned by {leaf_b_turn}"
        );
        assert!(
            leaf_b_shift < MOVED_TRANSLATION,
            "the other leaf moved by {leaf_b_shift} u"
        );
    }
    /// A vehicle's frame is an anchored body; once the converter keeps compound children under
    /// their body, its compressed mesh becomes a triangle mesh of that anchor.
    #[test]
    fn an_anchored_body_carrying_a_triangle_mesh_is_fixed_and_holds_a_falling_bone() {
        let floor = json!({
            "type": "trimesh",
            "vertices": [[-5.0, 0.0, -5.0], [5.0, 0.0, -5.0], [5.0, 0.0, 5.0], [-5.0, 0.0, 5.0]],
            // Wound counter-clockwise seen from above: the faces point up, as converted meshes'
            // walkable faces do; the collider keeps internal edges fixed by the face normals.
            "indices": [[0, 2, 1], [0, 3, 2]],
        });
        let frame_body = json!({
            "node": "Frame", "mass": 0.0, "anchor": true, "damping": [0.0, 0.0],
            "rest": frame(0.0, 0.0, 0.0), "shapes": [floor], "node_parent": null,
        });
        let sidecar = json!({
            "version": 2,
            "bodies": [frame_body, bone("Door", 3.0, None, None)],
            "constraints": [],
        });
        let mut scene = Scene::with_sidecar(false, &sidecar);
        run_ticks(&mut scene.context, 10);
        let fixed_trimeshes = scene
            .context
            .world
            .colliders
            .iter()
            .filter(|(_, collider)| collider.shape().as_trimesh().is_some())
            .filter_map(|(_, collider)| collider.parent())
            .filter(|&body| scene.context.world.bodies[body].is_fixed())
            .count();
        assert_eq!(fixed_trimeshes, 1, "the anchor holds the triangle mesh");

        scene.context.world.wake_up_all(true);
        run_ticks(&mut scene.context, 3 * 60);
        let door = scene.positions();
        assert_eq!(door.len(), 1, "only the door simulates");
        assert!(
            (door[0].y - (SKELETON_AT.y + BONE_RADIUS)).abs() < 0.1,
            "the door rests on the anchor's mesh, at {}",
            door[0]
        );
    }

    fn assert_in_the_authored_pose(scene: &Scene) {
        let expected = [3.0, 4.0, 5.0];
        for (position, height) in scene.positions().iter().zip(expected) {
            assert!(
                position.abs_diff_eq(Vec3::new(100.0, height, -500.0), 1e-3),
                "{position}"
            );
        }
    }

    #[test]
    fn a_frozen_ragdoll_spawns_asleep_and_costs_no_steps() {
        let scene = Scene::folded(true);
        assert_eq!(scene.bones().len(), BONE_COUNT);
        assert!(scene.is_asleep());
        assert!(!scene.context.needs_step());
        assert_in_the_authored_pose(&scene);
    }

    /// The game's order: the frame that spawned the ragdoll folds before the next tick steps.
    fn spawned_then_folded() -> Scene {
        let mut scene = Scene::new(true);
        scene.context.fold();
        scene
    }

    #[test]
    fn a_frozen_ragdoll_keeps_its_preset_sleep_timer_through_a_fold() {
        let scene = spawned_then_folded();

        assert!(
            scene
                .bones()
                .iter()
                .all(|bone| bone.activation().is_eligible_for_sleep())
        );
    }

    /// A frozen ragdoll whose pelvis, authored 3 u above the placement, reaches `depth` into the
    /// terrain: its first contact is found by the fold itself.
    fn frozen_ragdoll_in_its_floor_after_a_fold(depth: f32) -> Scene {
        let lying_at = Vec3::new(SKELETON_AT.x, BONE_RADIUS - depth - 3.0, SKELETON_AT.z);
        let mut scene = Scene::placed(true, None, lying_at);
        scene.context.fold();
        scene
    }

    fn assert_touches_the_floor_and_keeps_its_preset_timer(scene: &Scene) {
        let bones = scene.bones();
        let world = &scene.context.world;
        assert!(
            bones
                .iter()
                .any(|bone| touching_pairs(world, bone).next().is_some())
        );
        assert!(
            bones
                .iter()
                .all(|bone| bone.activation().is_eligible_for_sleep())
        );
    }

    #[test]
    fn a_frozen_ragdoll_lying_on_the_ground_keeps_its_preset_sleep_timer_through_a_fold() {
        let scene = frozen_ragdoll_in_its_floor_after_a_fold(0.0);

        assert_touches_the_floor_and_keeps_its_preset_timer(&scene);
    }

    /// Authored poses may sit in their floor; the zero-time step pushes nothing out this shallow.
    #[test]
    fn a_frozen_ragdoll_authored_slightly_inside_its_floor_keeps_its_preset_sleep_timer_through_a_fold()
     {
        let scene = frozen_ragdoll_in_its_floor_after_a_fold(0.04);

        assert_touches_the_floor_and_keeps_its_preset_timer(&scene);
    }

    /// A frozen ragdoll overlapping a body asleep in its own right is frozen until disturbed with
    /// it: the island they share stays asleep only if the body keeps its armed timer too.
    #[test]
    fn a_resting_body_a_frozen_ragdoll_spawns_into_keeps_its_sleep_timer_through_a_fold() {
        let mut context = context_with_crate(sleeping_context(), CRATE_HALF_EXTENT);
        run_ticks(&mut context, 1);
        let crate_body = crate_handle(&context);
        context.world.bodies[crate_body].wake_up(false);
        let crate_at = context.world.bodies[crate_body].translation();
        let overlap = 0.02;
        // The pelvis, authored 3 u above the placement, rests on the terrain against the crate.
        let pelvis_at = crate_at + Vec3::new(CRATE_HALF_EXTENT + BONE_RADIUS - overlap, 0.0, 0.0);
        let mut scene = Scene::placed_in(
            context,
            false,
            &chain_sidecar(None),
            pelvis_at - Vec3::new(0.0, 3.0, 0.0),
        );
        assert!(!scene.bones().is_empty(), "the ragdoll spawned");

        scene.context.fold();

        assert!(
            scene.context.world.bodies[crate_body]
                .activation()
                .is_eligible_for_sleep()
        );
    }

    /// A cell streaming in after the ragdoll's floor contact was found may bring a static mesh
    /// that reaches into a bone; the ragdoll must still sleep in its authored pose.
    #[test]
    fn a_frozen_ragdoll_keeps_its_authored_pose_when_a_later_fold_streams_a_static_collider_into_it()
     {
        let mut scene = frozen_ragdoll_in_its_floor_after_a_fold(0.0);
        let authored = sorted_by_height(scene.positions());
        let low = authored[0];
        scene.context.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5).translation(Vec3::new(
                low.x + BONE_RADIUS + 0.5 - 0.04,
                low.y,
                low.z,
            )),
            None,
        );
        scene.context.dirty = true;

        scene.context.fold();
        run_ticks(&mut scene.context, 120);

        let after = sorted_by_height(scene.positions());
        assert!(
            (after[2].y - authored[2].y).abs() < 0.2,
            "top bone {} -> {}",
            authored[2].y,
            after[2].y
        );
    }

    #[test]
    fn a_frozen_ragdoll_folded_before_its_first_step_sleeps_in_its_authored_pose() {
        let mut scene = spawned_then_folded();

        run_ticks(&mut scene.context, 10);

        assert!(scene.is_asleep());
        assert_in_the_authored_pose(&scene);
    }

    #[test]
    fn a_disturbed_ragdoll_collapses_stays_finite_and_within_joint_limits() {
        let mut scene = Scene::folded(true);
        scene.context.world.wake_up_all(true);
        let mut tick = 0;
        while scene.context.needs_step() && tick < 3 * TEN_SECONDS {
            scene.context.step();
            tick += 1;
            let bones = scene.bones();
            for body in &bones {
                assert!(
                    body.translation().is_finite() && body.linvel().is_finite(),
                    "tick {tick}"
                );
            }
            for (parent, child) in [(0, 1), (1, 2)] {
                assert_within_joint_limits(bones[parent], bones[child], tick);
                assert_joint_pivots_meet(bones[parent], bones[child], tick);
            }
        }
        assert!(scene.is_asleep(), "still simulating after {tick} ticks");
        for position in scene.positions() {
            assert!(
                position.y > BONE_RADIUS * 0.6 && position.y < 5.0,
                "bone at {position} did not settle on the ground"
            );
        }
    }

    #[test]
    fn a_ragdoll_only_sleeps_after_staying_inside_the_envelope_for_the_whole_window() {
        let settings = RagdollSettings::default();
        let window_ticks = (settings.window_seconds / FIXED_DT) as usize;
        let mut scene = Scene::folded(true);
        scene.context.world.wake_up_all(true);
        let mut history: Vec<Vec<Vec3>> = Vec::new();
        while scene.context.needs_step() && history.len() < 3 * TEN_SECONDS as usize {
            scene.context.step();
            history.push(scene.positions());
        }
        assert!(scene.is_asleep());
        assert!(
            history.len() > window_ticks,
            "it cannot sleep before one window has passed"
        );
        let last = &history[history.len() - window_ticks..];
        for bone in 0..BONE_COUNT {
            let travelled = last
                .iter()
                .map(|positions| positions[bone])
                .fold((Vec3::MAX, Vec3::MIN), |(low, high), p| {
                    (low.min(p), high.max(p))
                });
            let range = (travelled.1 - travelled.0).length();
            assert!(
                range <= settings.envelope + 0.01,
                "bone {bone} moved {range} u inside the last {} s before sleeping",
                settings.window_seconds
            );
        }
    }

    #[test]
    fn a_ragdoll_falling_without_ground_reverts_to_static_collision_after_eight_seconds() {
        let mut scene = Scene::folded(false);
        scene.context.world.wake_up_all(true);
        // 8 s of contact-free awake time is 16 half-second checks; allow a few ticks of slack for the check cadence.
        run_ticks(&mut scene.context, 7 * 60 + 30);
        assert_eq!(scene.bones().len(), BONE_COUNT, "still simulating at 7.5 s");
        run_ticks(&mut scene.context, 90);
        assert!(scene.bones().is_empty(), "reverted by 9 s");
        assert_eq!(
            scene.context.collider_count(),
            1,
            "the legacy collider is back"
        );
        let mut poses = RagdollPoses::default();
        scene.context.ragdoll_poses(&mut poses);
        assert_eq!(poses.released, [scene.entity]);
    }

    #[test]
    fn a_legacy_collider_reinserted_by_the_ragdoll_revert_is_audited_before_the_next_step() {
        let mut scene = Scene::folded(false);
        scene.context.world.wake_up_all(true);
        scene
            .context
            .ragdolls
            .set_refr_translation(scene.entity, Vec3::splat(f32::NAN));
        let mut ticks = 0;
        while !scene.bones().is_empty() && ticks < 9 * 60 {
            scene.context.step();
            ticks += 1;
        }
        assert!(scene.bones().is_empty(), "reverted by 9 s");
        assert_eq!(
            scene.context.collider_count(),
            1,
            "the legacy collider is back"
        );
        assert!(scene.context.dirty, "the revert flags the set as changed");
        scene.context.step();
        assert_eq!(
            scene.context.collider_count(),
            0,
            "the unsound legacy collider was quarantined"
        );
    }

    #[test]
    fn a_ragdoll_resting_on_the_ground_is_never_reverted() {
        let mut scene = Scene::folded(true);
        scene.context.world.wake_up_all(true);
        run_ticks(&mut scene.context, 20 * 60);
        assert_eq!(scene.bones().len(), BONE_COUNT);
    }

    #[test]
    fn a_moved_ragdoll_respawns_where_it_lay_when_its_cell_returns() {
        let mut scene = Scene::folded(true);
        scene.context.world.wake_up_all(true);
        run_ticks(&mut scene.context, 3 * TEN_SECONDS);
        let settled = sorted_by_height(scene.positions());
        scene.context.remove_cell(NEIGHBOUR_CELL);
        assert!(scene.bones().is_empty());
        scene
            .context
            .add_cell(NEIGHBOUR_CELL, &scene.batch, Some(&scene.baked));
        let mut poses = RagdollPoses::default();
        scene.context.ragdoll_poses(&mut poses);
        run_ticks(&mut scene.context, 10);
        assert_eq!(
            poses.entries.len(),
            1,
            "the renderer is told to skin it again"
        );
        assert_eq!(poses.entries[0].entity, scene.entity);
        for (restored, before) in sorted_by_height(scene.positions()).iter().zip(&settled) {
            assert!(
                restored.abs_diff_eq(*before, 1e-4),
                "{restored} vs {before}"
            );
        }
        assert!(scene.is_asleep(), "it was asleep when its cell left");
    }

    #[test]
    fn a_ragdoll_that_never_moved_leaves_no_remembered_pose() {
        let mut scene = Scene::folded(true);
        scene.context.remove_cell(NEIGHBOUR_CELL);
        scene
            .context
            .add_cell(NEIGHBOUR_CELL, &scene.batch, Some(&scene.baked));
        assert!(!scene.context.ragdoll_has_pose(scene.entity));
    }

    #[test]
    fn a_ragdoll_whose_sidecar_did_not_bake_stays_static() {
        let scene = Scene::new(false);
        let mut without_ragdolls = scene.baked.clone();
        without_ragdolls.ragdolls.clear();
        let mut context = wake_context();
        context.add_cell(NEIGHBOUR_CELL, &scene.batch, Some(&without_ragdolls));
        context.set_physics_center(NEIGHBOUR_CELL, 1);
        run_ticks(&mut context, 10);
        assert_eq!(context.world.bodies.len(), 0);
        assert_eq!(context.collider_count(), 1);
    }

    const BONE_MATERIAL: u32 = 0xB0_0E;
    const WATER_HEIGHT: f32 = 100.0;

    fn bone_water(layer: u8, part: u8) -> serde_json::Value {
        json!({ "layer": layer, "part": part, "materials": [[BONE_MATERIAL, 1]] })
    }

    fn water_scene(water: Option<&serde_json::Value>) -> Scene {
        let mut scene = Scene::with_bone_water(true, water);
        scene
            .context
            .set_material_buoyancy_table(Arc::new(MaterialBuoyancy::new([(BONE_MATERIAL, 1.0)])));
        scene
            .context
            .set_water_query(Some(crate::sim::water_physics::infinite_plane(
                WATER_HEIGHT,
            )));
        scene
    }

    fn run_in_water(scene: &mut Scene, ticks: u32) {
        for _ in 0..ticks {
            scene.context.update_water(SKELETON_AT);
            if scene.context.needs_step() {
                scene.context.step();
            }
        }
    }

    fn gravity_scales(scene: &Scene) -> Vec<f32> {
        scene
            .bones()
            .iter()
            .map(|body| body.gravity_scale())
            .collect()
    }

    #[test]
    fn a_folding_ragdoll_keeps_the_fold_s_gravity_scale_and_joins_the_water_once_folded() {
        let mut scene = water_scene(Some(&bone_water(10, 0)));
        scene.context.update_water(SKELETON_AT);
        assert_eq!(
            gravity_scales(&scene),
            [0.0; BONE_COUNT],
            "the fold runs gravity-free; the water pass leaves it alone"
        );
        run_in_water(&mut scene, 10);
        assert_eq!(gravity_scales(&scene), [0.1; BONE_COUNT]);
    }

    #[test]
    fn a_ragdoll_in_water_floats_up_from_its_resting_height() {
        let mut scene = water_scene(Some(&bone_water(10, 0)));
        run_in_water(&mut scene, 120);
        let heights = scene.positions().iter().map(|p| p.y).collect::<Vec<_>>();
        assert!(
            heights.iter().all(|y| *y > 5.5),
            "buoyant bones rise above their spawn heights {heights:?}"
        );
    }

    #[test]
    fn ragdoll_bones_on_an_untracked_layer_are_ignored_by_the_water() {
        let mut scene = water_scene(Some(&bone_water(19, 0)));
        run_in_water(&mut scene, 10);
        assert_eq!(gravity_scales(&scene), [1.0; BONE_COUNT]);
    }

    #[test]
    fn ragdoll_bones_without_water_data_are_ignored_by_the_water() {
        let mut scene = water_scene(None);
        run_in_water(&mut scene, 10);
        assert_eq!(gravity_scales(&scene), [1.0; BONE_COUNT]);
    }

    #[test]
    fn leaving_the_water_restores_full_gravity_on_ragdoll_bones() {
        let mut scene = water_scene(Some(&bone_water(10, 0)));
        run_in_water(&mut scene, 10);
        scene.context.set_water_query(Some(Box::new(|_| None)));
        run_in_water(&mut scene, 1);
        assert_eq!(gravity_scales(&scene), [1.0; BONE_COUNT]);
    }

    #[test]
    fn disabling_the_model_reverts_live_ragdolls_to_static_colliders() {
        let mut scene = Scene::folded(true);
        scene.context.disable_ragdoll_model(SKELETON_PATH);
        assert!(scene.bones().is_empty());
        scene.context.step();
        scene.context.set_physics_center(NEIGHBOUR_CELL, 1);
        run_ticks(&mut scene.context, 10);
        assert!(
            scene.bones().is_empty(),
            "never a ragdoll again this session"
        );
    }
}

mod ground_surface {
    use super::*;

    const SLAB_PATH: &str = "meshes\\slab.glb";
    const SLAB_REF: &str = "0A0002:Fallout4.esm";
    const DIRT: u32 = 0xD127;
    const CONCRETE: u32 = 0xC0C3;

    fn material_box(centre_x: f32, material: u32) -> PartShape {
        PartShape {
            material,
            ..box_shape_posed(1.0, Vec3::new(centre_x, 0.0, 0.0), Quat::IDENTITY)
        }
    }

    fn context_with_slab(parts: Vec<PartShape>, dynamic: bool) -> PhysicsContext {
        let mut batch = ground_batch();
        batch.objects.push(object_group(
            SLAB_PATH,
            vec![placement(SLAB_REF, Vec3::new(100.0, 0.0, -100.0))],
            dynamic,
            dynamic.then_some(CRATE_MASS),
        ));
        let baked = bake(&batch, &[(SLAB_PATH, parts)]);
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.step();
        context
    }

    fn surface_at(context: &PhysicsContext, x: f32, z: f32) -> SurfaceMaterial {
        context.ground_surface(Vec3::new(x, 10.0, z), 100.0)
    }

    #[test]
    fn each_material_of_one_mesh_is_reported_where_the_ray_hits_it() {
        let context = context_with_slab(
            vec![
                material_box(-2.0, DIRT),
                material_box(2.0, CONCRETE),
                material_box(-2.0, DIRT),
            ],
            false,
        );
        assert_eq!(
            surface_at(&context, 98.0, -100.0),
            SurfaceMaterial::Hash(DIRT)
        );
        assert_eq!(
            surface_at(&context, 102.0, -100.0),
            SurfaceMaterial::Hash(CONCRETE)
        );
    }

    #[test]
    fn rays_still_name_the_mesh_whatever_its_material() {
        let context = context_with_slab(vec![material_box(0.0, CONCRETE)], false);
        let hit = context
            .ray_attribution(Vec3::new(100.0, 10.0, -100.0), Vec3::NEG_Y, 100.0)
            .unwrap();
        assert_eq!(hit.mesh_path, SLAB_PATH);
        assert_eq!(hit.ref_id.as_deref(), Some(SLAB_REF));
    }

    #[test]
    fn terrain_reports_the_hit_point() {
        let context = context_with_slab(vec![material_box(0.0, CONCRETE)], false);
        let SurfaceMaterial::Terrain { point } = surface_at(&context, 300.0, -300.0) else {
            panic!("expected terrain");
        };
        assert!((point[0] - 300.0).abs() < 1e-3 && (point[2] + 300.0).abs() < 1e-3);
        assert!(point[1].abs() < 1e-3, "ground is at 0, got {}", point[1]);
    }

    #[test]
    fn a_collider_without_material_and_a_miss_report_none() {
        let context = context_with_slab(vec![material_box(0.0, 0)], false);
        assert_eq!(surface_at(&context, 100.0, -100.0), SurfaceMaterial::None);
        assert_eq!(
            context.ground_surface(Vec3::new(100.0, 10.0, -100.0), 1.0),
            SurfaceMaterial::None,
            "ground out of reach"
        );
    }

    #[test]
    fn dynamic_bodies_report_the_material_their_colliders_carry() {
        let with_material = context_with_slab(vec![material_box(0.0, DIRT)], true);
        assert_eq!(
            surface_at(&with_material, 100.0, -100.0),
            SurfaceMaterial::Hash(DIRT)
        );
        let without = context_with_slab(vec![material_box(0.0, 0)], true);
        assert_eq!(surface_at(&without, 100.0, -100.0), SurfaceMaterial::None);
    }

    #[test]
    fn a_moving_platform_reports_the_material_of_its_shapes() {
        let mut platform = material_box(0.0, CONCRETE);
        platform.joint = Some(0);
        let context = context_with_slab(vec![platform], false);
        assert!(
            context
                .world
                .bodies
                .iter()
                .any(|(_, body)| body.is_kinematic()),
            "the shape rides a kinematic body"
        );
        assert_eq!(
            surface_at(&context, 100.0, -100.0),
            SurfaceMaterial::Hash(CONCRETE)
        );
    }

    fn collider_materials(context: &PhysicsContext, body: &RigidBody) -> Vec<u32> {
        let mut materials: Vec<u32> = body
            .colliders()
            .iter()
            .map(|handle| {
                let slot = unpack_path(context.world.colliders[*handle].user_data);
                context.paths.get(slot).expect("an attributed collider").1
            })
            .collect();
        materials.sort_unstable();
        materials
    }

    #[test]
    fn each_collider_of_a_dynamic_body_carries_the_slot_of_its_material() {
        let context = context_with_slab(
            vec![material_box(-2.0, DIRT), material_box(2.0, CONCRETE)],
            true,
        );
        let body = the_crate(&context);
        assert_eq!(
            collider_materials(&context, body),
            [DIRT.min(CONCRETE), DIRT.max(CONCRETE)]
        );
    }

    #[test]
    fn the_parts_of_a_compound_body_each_carry_the_slot_of_their_material() {
        let batch = weapon_batch(1.0, true);
        let baked = bake(
            &batch,
            &[
                (RECEIVER_PATH, vec![material_box(0.0, DIRT)]),
                (GRIP_PATH, vec![material_box(0.0, CONCRETE)]),
            ],
        );
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        assert_eq!(context.dynamic_body_count(), 1);
        assert_eq!(
            collider_materials(&context, the_crate(&context)),
            [DIRT.min(CONCRETE), DIRT.max(CONCRETE)]
        );
    }

    #[test]
    fn a_placement_of_a_ragdoll_capable_mesh_keeps_its_shapes_materials_before_it_wakes() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join("body.col.json");
        std::fs::write(
            &sidecar,
            serde_json::to_vec(&json!({
                "version": 2,
                "bodies": [{
                    "node": "Pelvis", "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
                    "rest": { "t": [0.0, 3.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0] },
                    "shapes": [{ "type": "sphere", "radius": 0.5 }],
                    "node_parent": null,
                }],
                "constraints": [],
            }))
            .unwrap(),
        )
        .unwrap();
        let mut batch = ground_batch();
        let mut group = object_group(
            SLAB_PATH,
            vec![placement(SLAB_REF, Vec3::new(100.0, 0.0, -100.0))],
            true,
            Some(CRATE_MASS),
        );
        group.ragdoll_sidecar = Some(sidecar.to_str().unwrap().to_owned());
        batch.objects.push(group);
        let baked = bake(&batch, &[(SLAB_PATH, vec![material_box(0.0, CONCRETE)])]);
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.step();
        assert_eq!(
            surface_at(&context, 100.0, -100.0),
            SurfaceMaterial::Hash(CONCRETE)
        );
    }

    #[test]
    fn a_collider_that_is_neither_terrain_nor_attributed_reports_no_material_and_warns_once() {
        let log = crate::audio::test_support::SharedBuffer::default();
        let _guard = log.capture("openfo4=warn");
        let mut context = context_with_slab(vec![material_box(0.0, DIRT)], false);
        context.world.insert_collider(
            ColliderBuilder::cuboid(1.0, 1.0, 1.0)
                .translation(Vec3::new(500.0, 0.0, -500.0))
                .user_data(0),
            None,
        );
        context.step();
        for _ in 0..3 {
            assert_eq!(surface_at(&context, 500.0, -500.0), SurfaceMaterial::None);
        }
        let logged = log.drain();
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(
            logged.contains("neither terrain nor attributed"),
            "{logged}"
        );
    }

    #[test]
    fn a_collider_with_an_unknown_path_slot_reports_no_material_and_warns_once() {
        const UNKNOWN_SLOT: u32 = 4_000_017;
        let log = crate::audio::test_support::SharedBuffer::default();
        let _guard = log.capture("openfo4=warn");
        let mut context = context_with_slab(vec![material_box(0.0, DIRT)], false);
        context.world.insert_collider(
            ColliderBuilder::cuboid(1.0, 1.0, 1.0)
                .translation(Vec3::new(500.0, 0.0, -500.0))
                .user_data(pack_path(UNKNOWN_SLOT)),
            None,
        );
        context.step();
        for _ in 0..3 {
            assert_eq!(surface_at(&context, 500.0, -500.0), SurfaceMaterial::None);
        }
        let logged = log.drain();
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(logged.contains(&UNKNOWN_SLOT.to_string()), "{logged}");
    }

    #[test]
    fn only_the_terrain_collider_is_terrain_and_it_stops_being_so_with_its_cell() {
        let mut context = context_with_slab(vec![material_box(0.0, DIRT)], false);
        assert!(matches!(
            surface_at(&context, 300.0, -300.0),
            SurfaceMaterial::Terrain { .. }
        ));
        assert_eq!(context.terrain_colliders.len(), 1);
        context.remove_cell(GROUND_CELL);
        context.fold();
        assert!(context.terrain_colliders.is_empty());
    }
}

mod item_removal {
    use super::*;
    use crate::sim::carry::{GRAB_MASS_LIMIT, View};
    use crate::sim::physics::test_support::{body_probe, pinned_group};

    const WIDGET_PATH: &str = "meshes\\widget.glb";
    const WIDGET_REF: &str = "0F7A01:Test.esm";
    const OTHER_REF: &str = "0F7A02:Test.esm";
    const UNPLACED_REF: &str = "0F7AFF:Test.esm";
    const WIDGET_AT: Vec3 = Vec3::new(120.0, 1.0, -90.0);
    const OTHER_AT: Vec3 = Vec3::new(160.0, 1.0, -90.0);
    const WIDGET_HALF_EXTENT: f32 = 1.0;
    const WIDGET_MASS: f32 = 20.0;
    const FAR_CELL: CellGrid = (40, 40);

    fn widget() -> EntityId {
        refr_entity_id(WIDGET_REF)
    }

    fn other() -> EntityId {
        refr_entity_id(OTHER_REF)
    }

    #[derive(Clone, Copy)]
    enum Kind {
        Dynamic { mass: f32 },
        Pinned,
        Static,
    }

    fn widgets_of(kind: Kind) -> (CellColliderBatch, BakedCellColliders) {
        let mut batch = ground_batch();
        let placements = vec![
            placement(WIDGET_REF, WIDGET_AT),
            placement(OTHER_REF, OTHER_AT),
        ];
        batch.objects.push(match kind {
            Kind::Dynamic { mass } => object_group(WIDGET_PATH, placements, true, Some(mass)),
            Kind::Pinned => pinned_group(WIDGET_PATH, placements),
            Kind::Static => object_group(WIDGET_PATH, placements, false, None),
        });
        let baked = bake(
            &batch,
            &[(WIDGET_PATH, vec![box_shape(WIDGET_HALF_EXTENT)])],
        );
        (batch, baked)
    }

    fn context_with(mut context: PhysicsContext, kind: Kind) -> PhysicsContext {
        let (batch, baked) = widgets_of(kind);
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context
    }

    fn dynamic_widgets(context: PhysicsContext) -> PhysicsContext {
        context_with(context, Kind::Dynamic { mass: WIDGET_MASS })
    }

    fn view() -> View {
        View {
            yaw: 0.0,
            pitch: -0.5,
        }
    }

    #[test]
    fn removing_a_sleeping_body_takes_its_body_collider_and_cell_entry_with_it() {
        let mut context = dynamic_widgets(sleeping_context());
        run_ticks(&mut context, 1);
        assert!(body_probe(&context, widget()).sleeping);
        let handle = context.dyn_bodies[&widget()].handle;
        let colliders = context.collider_count();

        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));

        assert!(context.world.bodies.get(handle).is_none());
        assert_eq!(context.collider_count(), colliders - 1);
        assert!(!context.dyn_bodies.contains_key(&widget()));
        assert_eq!(context.cell_dyn[&GROUND_CELL], vec![other()]);
        assert_eq!(context.dynamic_body_count(), 1);
    }

    #[test]
    fn removing_a_body_wakes_the_sleeping_body_that_rested_on_it() {
        const RIDER_PATH: &str = "meshes\\rider.glb";
        const RIDER_REF: &str = "0F7A03:Test.esm";
        let mut batch = ground_batch();
        batch.objects.push(pinned_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
        ));
        batch.objects.push(object_group(
            RIDER_PATH,
            vec![placement(RIDER_REF, WIDGET_AT + Vec3::new(0.0, 2.0, 0.0))],
            true,
            Some(WIDGET_MASS),
        ));
        let baked = bake(
            &batch,
            &[
                (WIDGET_PATH, vec![box_shape(WIDGET_HALF_EXTENT)]),
                (RIDER_PATH, vec![box_shape(WIDGET_HALF_EXTENT)]),
            ],
        );
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        let rider = refr_entity_id(RIDER_REF);
        run_ticks(&mut context, 200);
        let resting_height = body_probe(&context, rider).translation.y;
        assert!(body_probe(&context, rider).sleeping);

        assert!(context.remove_ref(widget()).is_some());
        run_ticks(&mut context, 60);

        assert!(body_probe(&context, rider).translation.y < resting_height - 1.0);
    }

    #[test]
    fn removing_an_awake_body_leaves_the_others_simulating_and_publishes_no_pose_for_it() {
        let mut context = dynamic_widgets(wake_context());
        run_ticks(&mut context, 1);
        assert!(!body_probe(&context, widget()).sleeping);
        assert_eq!(context.active_dynamic_count(), 2);

        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));
        run_ticks(&mut context, 5);

        assert_eq!(context.active_dynamic_count(), 1);
        let mut poses = Vec::new();
        context.dynamic_poses(1.0, &mut poses);
        assert_eq!(
            poses.iter().map(|pose| pose.entity).collect::<Vec<_>>(),
            vec![other()]
        );
    }

    #[test]
    fn removing_a_carried_body_lets_go_of_it_as_picked_up() {
        let mut context = dynamic_widgets(wake_context());
        run_ticks(&mut context, 1);
        context
            .grab(widget(), Vec3::new(110.0, 5.0, -90.0), view())
            .expect("grabbed");

        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));

        assert_eq!(context.carried(), None);
        assert_eq!(context.take_release(), Some(ReleaseReason::PickedUp));
        assert!(context.player_dynamic_filter().exclude_rigid_body.is_none());
        run_ticks(&mut context, 3);
    }

    #[test]
    fn removing_a_pinned_body_takes_it_out_of_the_world() {
        let mut context = context_with(wake_context(), Kind::Pinned);
        let colliders = context.collider_count();

        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));

        assert!(!context.dyn_bodies.contains_key(&widget()));
        assert_eq!(context.collider_count(), colliders - 1);
        assert!(context.dyn_bodies.contains_key(&other()));
    }

    #[test]
    fn removing_an_entity_without_a_body_is_a_miss_and_changes_nothing() {
        let mut context = dynamic_widgets(wake_context());
        let colliders = context.collider_count();
        assert_eq!(context.remove_ref(refr_entity_id(UNPLACED_REF)), None);
        assert_eq!(context.dynamic_body_count(), 2);
        assert_eq!(context.collider_count(), colliders);
    }

    #[test]
    fn a_static_fallback_collider_has_no_body_to_remove() {
        let mut context = context_with(wake_context(), Kind::Static);
        let colliders = context.collider_count();
        assert_eq!(context.remove_ref(widget()), None);
        assert_eq!(context.collider_count(), colliders);
    }

    #[test]
    fn removing_the_same_entity_twice_misses_the_second_time() {
        let mut context = dynamic_widgets(wake_context());
        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));
        assert_eq!(context.remove_ref(widget()), None);
        assert_eq!(context.dynamic_body_count(), 1);
    }

    #[test]
    fn a_stale_cell_entry_or_body_handle_does_not_stop_the_removal() {
        let mut context = dynamic_widgets(wake_context());
        let handle = context.dyn_bodies[&widget()].handle;
        context.world.remove_body(handle);
        context.cell_dyn.clear();

        assert_eq!(context.remove_ref(widget()), Some(GROUND_CELL));
        assert!(!context.dyn_bodies.contains_key(&widget()));
        run_ticks(&mut context, 2);
    }

    #[test]
    fn a_removed_body_is_not_revived_when_the_dynamic_radius_moves() {
        let mut context = dynamic_widgets(wake_context());
        assert!(context.remove_ref(widget()).is_some());
        context.set_physics_center(FAR_CELL, 0);
        context.set_physics_center(GROUND_CELL, 2);
        assert!(!context.dyn_bodies.contains_key(&widget()));
        assert_eq!(context.active_dynamic_count(), 1);
    }

    #[test]
    fn the_cell_still_releases_every_cache_count_and_body_after_a_removal() {
        let mut context = dynamic_widgets(wake_context());
        assert!(context.remove_ref(widget()).is_some());
        context.remove_cell(GROUND_CELL);
        assert!(context.shape_cache.is_empty());
        assert!(context.cell_cache_keys.is_empty());
        assert!(context.dyn_bodies.is_empty());
        assert!(context.cell_dyn.is_empty());
        assert_eq!(context.dynamic_body_count(), 0);
        assert_eq!(context.collider_count(), 0);
    }

    #[test]
    fn a_skipped_reference_is_built_as_neither_body_collider_nor_cache_count() {
        let skip = HashSet::from([widget()]);
        for kind in [
            Kind::Dynamic { mass: WIDGET_MASS },
            Kind::Pinned,
            Kind::Static,
        ] {
            let (batch, baked) = widgets_of(kind);
            let mut whole = wake_context();
            whole.add_cell(GROUND_CELL, &batch, Some(&baked));
            let mut skipping = wake_context();
            skipping.add_cell_skipping(GROUND_CELL, &batch, Some(&baked), &skip);

            assert_eq!(skipping.collider_count(), whole.collider_count() - 1);
            assert_eq!(skipping.cell_cache_keys[&GROUND_CELL].len(), 1);
            assert_eq!(whole.cell_cache_keys[&GROUND_CELL].len(), 2);
            assert!(!skipping.dyn_bodies.contains_key(&widget()));
            assert_eq!(
                skipping.dyn_bodies.contains_key(&other()),
                !matches!(kind, Kind::Static)
            );
        }
    }

    #[test]
    fn removing_a_reference_takes_its_collider_or_body_and_leaves_its_neighbour() {
        for kind in [
            Kind::Dynamic { mass: WIDGET_MASS },
            Kind::Pinned,
            Kind::Static,
        ] {
            let mut context = context_with(wake_context(), kind);
            let colliders = context.collider_count();

            assert!(context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));

            assert_eq!(context.collider_count(), colliders - 1);
            assert!(!context.dyn_bodies.contains_key(&widget()));
            assert!(!context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));
            assert!(!context.remove_ref_colliders(GROUND_CELL, UNPLACED_REF));
        }
    }

    #[test]
    fn a_removed_static_reference_comes_back_as_added_objects() {
        let mut context = context_with(wake_context(), Kind::Static);
        let colliders = context.collider_count();
        context.remove_ref_colliders(GROUND_CELL, WIDGET_REF);
        let (mut batch, baked) = widgets_of(Kind::Static);
        batch.terrain = TerrainCollision::Absent;
        for group in &mut batch.objects {
            group
                .placements
                .retain(|placement| placement.ref_key.as_deref() == Some(WIDGET_REF));
        }

        context
            .add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();

        assert_eq!(context.collider_count(), colliders);
    }

    #[test]
    fn a_cell_registered_again_with_the_skip_set_keeps_the_picked_up_body_gone() {
        let (batch, baked) = widgets_of(Kind::Dynamic { mass: WIDGET_MASS });
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        assert!(context.remove_ref(widget()).is_some());

        context.remove_cell(GROUND_CELL);
        context.add_cell_skipping(
            GROUND_CELL,
            &batch,
            Some(&baked),
            &HashSet::from([widget()]),
        );
        context.set_physics_center(GROUND_CELL, 2);
        assert!(!context.dyn_bodies.contains_key(&widget()));
        assert!(context.dyn_bodies.contains_key(&other()));

        context.remove_cell(GROUND_CELL);
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        assert!(
            context.dyn_bodies.contains_key(&widget()),
            "without the skip set the same registration rebuilds it"
        );
    }

    #[test]
    fn a_pinned_body_stays_fixed_and_ungrabbable_wherever_the_dynamic_radius_goes() {
        let mut context = context_with(wake_context(), Kind::Pinned);
        for centre in [FAR_CELL, GROUND_CELL] {
            context.set_physics_center(centre, 2);
            run_ticks(&mut context, 3);
            let probe = body_probe(&context, widget());
            assert!(!probe.dynamic);
            assert_eq!(probe.translation, WIDGET_AT);
            assert!(!context.is_grabbable(widget()));
            assert!(!context.can_carry(widget()));
        }
        assert_eq!(context.active_dynamic_count(), 0);
        let mut poses = Vec::new();
        context.dynamic_poses(1.0, &mut poses);
        assert!(poses.is_empty());
        assert!(
            context
                .grab(widget(), Vec3::new(110.0, 5.0, -90.0), view())
                .is_err()
        );
    }

    #[test]
    fn a_loose_body_is_carriable_up_to_the_grab_mass_limit() {
        for (mass, carriable) in [
            (GRAB_MASS_LIMIT - 35.0, true),
            (GRAB_MASS_LIMIT, true),
            (GRAB_MASS_LIMIT + 35.0, false),
        ] {
            let context = context_with(wake_context(), Kind::Dynamic { mass });
            assert!(context.is_grabbable(widget()), "mass {mass}");
            assert_eq!(context.can_carry(widget()), carriable, "mass {mass}");
        }
    }

    #[test]
    fn a_body_outside_the_dynamic_radius_or_missing_is_not_carriable() {
        let mut context = dynamic_widgets(wake_context());
        assert!(context.can_carry(widget()));
        context.set_physics_center(FAR_CELL, 0);
        assert!(!context.can_carry(widget()));
        assert!(!context.can_carry(refr_entity_id(UNPLACED_REF)));
    }

    #[test]
    fn the_runtime_plugin_owns_the_first_attribution_slot_before_any_cell_loads() {
        let mut context = PhysicsContext::new();
        assert_eq!(context.plugin_slot(RUNTIME_REF_PLUGIN), Some(1));
        assert_eq!(context.plugin_slot("Fallout4.esm"), Some(2));
    }

    #[test]
    fn pinned_bodies_are_tracked_but_not_counted_as_dynamic() {
        let context = context_with(wake_context(), Kind::Pinned);
        assert_eq!(context.tracked_body_count(), 2);
        assert_eq!(context.dynamic_body_count(), 0);
    }
}

mod object_adding {
    use super::*;
    use crate::sim::physics::test_support::{body_probe, pinned_group};

    const DROP_PATH: &str = "meshes\\dropped.glb";
    const DROP_REF: &str = "00000C:*dropped";
    const AUTHORED_PATH: &str = "meshes\\authored.glb";
    const AUTHORED_REF: &str = "0F9A01:Test.esm";
    const DROP_AT: Vec3 = Vec3::new(140.0, 12.0, -60.0);
    const DROP_MASS: f32 = 6.0;
    const FAR_CELL: CellGrid = (40, 40);

    fn dropped() -> EntityId {
        refr_entity_id(DROP_REF)
    }

    fn drop_batch() -> (CellColliderBatch, BakedCellColliders) {
        let batch = CellColliderBatch {
            objects: vec![object_group(
                DROP_PATH,
                vec![placement(DROP_REF, DROP_AT)],
                true,
                Some(DROP_MASS),
            )],
            ..CellColliderBatch::default()
        };
        let baked = bake(&batch, &[(DROP_PATH, vec![box_shape(1.0)])]);
        (batch, baked)
    }

    fn registered_cell(mut context: PhysicsContext) -> PhysicsContext {
        let mut batch = ground_batch();
        batch.objects.push(pinned_group(
            AUTHORED_PATH,
            vec![placement(AUTHORED_REF, Vec3::new(60.0, 0.5, -60.0))],
        ));
        let baked = bake(&batch, &[(AUTHORED_PATH, vec![box_shape(0.5)])]);
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context
    }

    #[test]
    fn a_dropped_body_is_awake_at_once_and_falls_even_when_new_clutter_would_sleep() {
        let mut context = registered_cell(sleeping_context());
        let (batch, baked) = drop_batch();

        assert_eq!(
            context.add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new()),
            Ok(())
        );

        let probe = body_probe(&context, dropped());
        assert!(probe.dynamic && !probe.sleeping);
        run_ticks(&mut context, 30);
        assert!(body_probe(&context, dropped()).translation.y < DROP_AT.y - 1.0);
        let mut poses = Vec::new();
        context.dynamic_poses(1.0, &mut poses);
        assert_eq!(
            poses.iter().map(|pose| pose.entity).collect::<Vec<_>>(),
            vec![dropped()]
        );
    }

    #[test]
    fn a_body_added_outside_the_dynamic_radius_stays_fixed_until_the_radius_reaches_it() {
        let mut context = registered_cell(sleeping_context());
        context.set_physics_center(FAR_CELL, 0);
        let (batch, baked) = drop_batch();
        context
            .add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();
        assert!(!body_probe(&context, dropped()).dynamic);

        context.set_physics_center(GROUND_CELL, 2);

        let probe = body_probe(&context, dropped());
        assert!(probe.dynamic && !probe.sleeping);
    }

    #[test]
    fn an_added_object_in_the_skip_set_adds_nothing() {
        let mut context = registered_cell(wake_context());
        let (batch, baked) = drop_batch();
        let colliders = context.collider_count();
        let bodies = context.tracked_body_count();
        let keys = context.cell_cache_keys[&GROUND_CELL].len();

        let skip = HashSet::from([dropped()]);
        assert_eq!(
            context.add_objects(GROUND_CELL, &batch, Some(&baked), &skip),
            Ok(())
        );

        assert_eq!(context.collider_count(), colliders);
        assert_eq!(context.tracked_body_count(), bodies);
        assert_eq!(context.cell_cache_keys[&GROUND_CELL].len(), keys);
        assert!(!context.dyn_bodies.contains_key(&dropped()));
    }

    #[test]
    fn objects_added_to_an_unregistered_cell_are_refused_and_nothing_is_built() {
        let mut context = registered_cell(wake_context());
        let (batch, baked) = drop_batch();
        let colliders = context.collider_count();

        assert_eq!(
            context.add_objects(FAR_CELL, &batch, Some(&baked), &HashSet::new()),
            Err(AddObjectsError::CellNotRegistered(FAR_CELL))
        );

        assert_eq!(context.collider_count(), colliders);
        assert!(!context.dyn_bodies.contains_key(&dropped()));
        assert!(!context.cell_colliders.contains_key(&FAR_CELL));
    }

    #[test]
    fn objects_added_and_then_the_cell_removed_leave_nothing_behind() {
        let mut context = registered_cell(wake_context());
        let (batch, baked) = drop_batch();
        context
            .add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();
        assert_eq!(context.cell_cache_keys[&GROUND_CELL].len(), 2);

        context.remove_cell(GROUND_CELL);

        assert!(context.shape_cache.is_empty());
        assert!(context.cell_cache_keys.is_empty());
        assert!(context.dyn_bodies.is_empty());
        assert!(context.cell_dyn.is_empty());
        assert_eq!(context.collider_count(), 0);
        assert!(context.world.bodies.is_empty());
    }

    #[test]
    fn a_dropped_body_can_be_removed_again_like_any_other() {
        let mut context = registered_cell(wake_context());
        let (batch, baked) = drop_batch();
        context
            .add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();
        assert_eq!(context.remove_ref(dropped()), Some(GROUND_CELL));
        assert!(!context.dyn_bodies.contains_key(&dropped()));
    }
}

mod scene_rays {
    use std::collections::HashMap;

    use super::*;
    use crate::sim::collision::{
        TERRAIN_QUAD_UNITS, TERRAIN_SAMPLES_PER_SIDE as SIDE, TerrainColliderSpec,
    };
    use crate::sim::grid_origin;
    use crate::sim::terrain_field::build_groups;

    /// Above every surface of the fixture.
    const TOP: f32 = 1_000.0;
    /// Far above the effect of a ray moved by under two millimetres on a surface this flat.
    const HEIGHT_TOLERANCE: f32 = 0.01;
    /// How far back from its target a slanted ray starts.
    const RUN_UP: f32 = 6.0;

    /// Gentle hills of the cell `grid`, rising at most 0.1 per unit, so a ray moved by a
    /// millimetre hits a height that differs by far less than the tolerance. Neighbouring cells
    /// agree on the samples they share.
    fn hills(grid: CellGrid) -> Arc<[f32]> {
        let quads = SIDE as i32 - 1;
        (0..SIDE * SIDE)
            .map(|index| {
                let sx = (grid.0 * quads + (index / SIDE) as i32) as f32;
                let sy = (grid.1 * quads + (index % SIDE) as i32) as f32;
                3.0 * (sx * 0.3).sin() * (sy * 0.2).cos() + 0.5 * ((sx + sy) * 0.9).sin()
            })
            .collect()
    }

    /// The terrain of `cells`, loaded the way the streamer does.
    fn context_with_hills(cells: &[CellGrid]) -> PhysicsContext {
        let mut context = wake_context();
        for &grid in cells {
            let batch = CellColliderBatch {
                terrain: TerrainCollision::Present(TerrainColliderSpec {
                    heights: hills(grid),
                }),
                objects: Vec::new(),
                primitives: Vec::new(),
            };
            context.add_cell(grid, &batch, None);
        }
        context.fold();
        context
    }

    /// The world position of sample `(sx, sy)` of `grid` and its height.
    fn vertex(grid: CellGrid, sx: usize, sy: usize) -> (f32, f32, f32) {
        let origin = grid_origin(grid);
        (
            origin.x + sx as f32 * TERRAIN_QUAD_UNITS,
            origin.z - sy as f32 * TERRAIN_QUAD_UNITS,
            hills(grid)[sx * SIDE + sy],
        )
    }

    /// Every vertex and every edge midpoint of the cell `grid`, as world `(x, z, height)`.
    fn grid_line_points(grid: CellGrid) -> Vec<(f32, f32, f32)> {
        let mut points = Vec::new();
        for sx in 0..SIDE {
            for sy in 0..SIDE {
                let (x, z, height) = vertex(grid, sx, sy);
                points.push((x, z, height));
                if sx + 1 < SIDE {
                    let (next_x, _, next) = vertex(grid, sx + 1, sy);
                    points.push((f32::midpoint(x, next_x), z, f32::midpoint(height, next)));
                }
                if sy + 1 < SIDE {
                    let (_, next_z, next) = vertex(grid, sx, sy + 1);
                    points.push((x, f32::midpoint(z, next_z), f32::midpoint(height, next)));
                }
            }
        }
        points
    }

    /// `(origin, dir)` of rays that cross the surface above `(x, z)` at `height`, in the
    /// directions on which parry's heightfield traversal misses when they run along a grid line.
    fn rays_through(x: f32, z: f32, height: f32) -> Vec<(&'static str, Vec3, Vec3)> {
        let target = Vec3::new(x, height, z);
        let from = |dir: Vec3| target - dir.normalize() * RUN_UP;
        let cases: [(&'static str, Vec3); 7] = [
            ("vertical", Vec3::NEG_Y),
            ("along x", Vec3::new(1.0, -0.5, 0.0)),
            ("along z", Vec3::new(0.0, -0.5, 1.0)),
            ("dx 2e-6", Vec3::new(2.0e-6, -1.0, 0.0)),
            ("dx 1e-5", Vec3::new(1.0e-5, -1.0, 0.0)),
            ("diagonal", Vec3::new(1.0, -1.0, 1.0)),
            ("anti-diagonal", Vec3::new(1.0, -1.0, -1.0)),
        ];
        cases
            .into_iter()
            .map(|(name, dir)| (name, from(dir), dir.normalize()))
            .collect()
    }

    /// Asserts that every ray hits the surface at the distance it was aimed for, give or take
    /// the tolerance and the rounding of its start, which far from the origin is coarser than it.
    fn assert_all_hit_where_aimed(context: &PhysicsContext, rays: &[(String, Vec3, Vec3)]) {
        let mut wrong = Vec::new();
        for (label, origin, dir) in rays {
            let tolerance = HEIGHT_TOLERANCE + 8.0 * ulp(origin.x.abs().max(origin.z.abs()));
            match context.static_ray_distance(*origin, *dir, 2.0 * TOP) {
                Some(dist) if (dist - RUN_UP).abs() < tolerance => {}
                found => wrong.push(format!("{label}: {found:?}")),
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} rays missed or hit elsewhere, first: {:?}",
            wrong.len(),
            rays.len(),
            &wrong[..wrong.len().min(5)]
        );
    }

    fn labelled(cell_points: &[(f32, f32, f32)]) -> Vec<(String, Vec3, Vec3)> {
        cell_points
            .iter()
            .flat_map(|&(x, z, height)| {
                rays_through(x, z, height)
                    .into_iter()
                    .map(move |(name, origin, dir)| (format!("{name} at ({x}, {z})"), origin, dir))
            })
            .collect()
    }

    #[test]
    fn rays_along_grid_lines_hit_the_terrain_where_they_are_aimed() {
        let context = context_with_hills(&[GROUND_CELL]);

        assert_all_hit_where_aimed(&context, &labelled(&grid_line_points(GROUND_CELL)));
    }

    #[test]
    fn rays_on_the_rim_next_to_an_unloaded_cell_hit_the_terrain_where_they_are_aimed() {
        // Corner-connected cells: one group whose box has the cells (1, 0) and (0, 1) removed.
        let cells = [GROUND_CELL, (1, 1)];
        let context = context_with_hills(&cells);
        let points: Vec<_> = cells
            .iter()
            .flat_map(|&grid| grid_line_points(grid))
            .collect();

        assert_all_hit_where_aimed(&context, &labelled(&points));
    }

    #[test]
    fn rays_along_grid_lines_hit_the_terrain_of_cells_far_from_the_origin() {
        for grid in [(-45, 40), (60, 60), (100, 100), (-60, -70)] {
            let context = context_with_hills(&[grid]);

            assert_all_hit_where_aimed(&context, &labelled(&grid_line_points(grid)));
        }
    }

    #[test]
    fn a_ray_inside_the_rim_hits_the_terrain_and_not_what_lies_below_it() {
        let rim_x = crate::sim::CELL_SIZE_WORLD;
        let mut batch = ground_batch();
        batch.objects.push(object_group(
            CRATE_PATH,
            vec![placement(CRATE_REF, Vec3::new(rim_x, -20.0, -100.0))],
            false,
            None,
        ));
        let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(5.0)])]);
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.fold();
        let origin = Vec3::new(rim_x - 0.0006, TOP, -100.0);

        let hit = context.ray_attribution(origin, Vec3::NEG_Y, 2.0 * TOP);

        let hit = hit.expect("the ray hits the ground");
        assert_eq!(hit.mesh_path, "terrain");
        assert!((hit.dist - TOP).abs() < HEIGHT_TOLERANCE, "{}", hit.dist);
        let distance = context.static_ray_distance(origin, Vec3::NEG_Y, 2.0 * TOP);
        assert!(distance.is_some_and(|dist| (dist - TOP).abs() < HEIGHT_TOLERANCE));
    }

    #[test]
    fn a_segment_to_a_point_just_above_steep_terrain_ends_at_the_point() {
        // 45 degrees: a ray moved a millimetre sideways but ending where the unmoved one would
        // has its end that far into the slope.
        let heights: Arc<[f32]> = (0..SIDE * SIDE)
            .map(|index| (index / SIDE) as f32 * TERRAIN_QUAD_UNITS)
            .collect();
        let batch = CellColliderBatch {
            terrain: TerrainCollision::Present(TerrainColliderSpec { heights }),
            objects: Vec::new(),
            primitives: Vec::new(),
        };
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, None);
        context.fold();
        let x = 10.5 * TERRAIN_QUAD_UNITS;
        let target = Vec3::new(x, x + 2.0e-4, -100.0);
        let from = Vec3::new(x, 200.0, -100.0);

        let hit = cast_scene_segment(&context.world, from, target, scene_query_filter());

        assert!(hit.is_none(), "{hit:?}");
        let below = Vec3::new(x, x - 0.01, -100.0);
        assert!(cast_scene_segment(&context.world, from, below, scene_query_filter()).is_some());
    }

    #[test]
    fn a_ray_that_misses_the_terrain_reports_no_hit() {
        let context = context_with_hills(&[GROUND_CELL]);

        let far_off = Vec3::new(50.0 * crate::sim::CELL_SIZE_WORLD, 50.0, 0.0);
        assert!(context.raycast_down(far_off, 100.0).is_none());
        assert!(
            context
                .static_ray_distance(Vec3::new(10.0, 50.0, -10.0), Vec3::Y, 100.0)
                .is_none()
        );
    }

    fn field_shape(heights: &Arc<[f32]>) -> (SharedShape, Pose) {
        let mut groups = build_groups(&HashMap::from([(GROUND_CELL, heights.clone())]));
        let group = groups.remove(0);
        (group.shape, group.pose)
    }

    /// Documents why `cast_scene_ray` moves its rays; when parry fixes this, the shift can go.
    #[test]
    fn parry_misses_vertical_rays_on_grid_lines_without_the_shift() {
        let heights = hills(GROUND_CELL);
        let (shape, pose) = field_shape(&heights);
        let points = grid_line_points(GROUND_CELL);
        let misses = points
            .iter()
            .filter(|&&(x, z, _)| {
                let ray = Ray::new(Vec3::new(x, TOP, z), Vec3::NEG_Y);
                shape.cast_ray(&pose, &ray, 2.0 * TOP, true).is_none()
            })
            .count();
        assert!(misses > 0, "none of {} rays missed", points.len());
    }

    #[test]
    fn every_scene_query_finds_the_terrain_under_a_vertical_ray_on_a_grid_line() {
        let context = context_with_hills(&[GROUND_CELL]);
        for (x, z, expected) in grid_line_points(GROUND_CELL) {
            let origin = Vec3::new(x, TOP, z);
            let context_line = format!("({x}, {z}), expected {expected}");
            let within = |y: f32| (y - expected).abs() < HEIGHT_TOLERANCE;

            let down = context.raycast_down(origin, 2.0 * TOP);
            assert!(
                down.is_some_and(within),
                "raycast_down {down:?} at {context_line}"
            );
            let static_hit = context.static_ray_distance(origin, Vec3::NEG_Y, 2.0 * TOP);
            assert!(
                static_hit.is_some_and(|dist| within(TOP - dist)),
                "static_ray_distance {static_hit:?} at {context_line}"
            );
            let attributed = context.ray_attribution(origin, Vec3::NEG_Y, 2.0 * TOP);
            assert!(
                attributed.is_some_and(|hit| hit.mesh_path == "terrain" && within(TOP - hit.dist)),
                "ray_attribution at {context_line}"
            );
        }
    }

    #[test]
    fn the_ground_surface_point_is_under_the_unshifted_origin() {
        let heights = hills(GROUND_CELL);
        let context = context_with_hills(&[GROUND_CELL]);
        let (x, z) = (4.0 * TERRAIN_QUAD_UNITS, -4.0 * TERRAIN_QUAD_UNITS);

        let surface = context.ground_surface(Vec3::new(x, TOP, z), 2.0 * TOP);

        let SurfaceMaterial::Terrain { point } = surface else {
            panic!("expected terrain, got {surface:?}");
        };
        assert_eq!((point[0], point[2]), (x, z));
        assert!((point[1] - heights[4 * SIDE + 4]).abs() < HEIGHT_TOLERANCE);
    }
}

/// Clutter activated in `ActivationMode::Sleep` gets its first contact update awake in a zero-time
/// pass and sleeps right after it, so contact recycling never keeps a solver hint written while
/// it slept.
mod activation_contact_pass {
    use super::*;
    use crate::sim::collision::ColShape;

    const FLOOR_PATH: &str = "meshes\\floor.glb";
    const FLOOR_REF: &str = "0A0F00:Fallout4.esm";
    const STACK_HEIGHT: usize = 3;
    pub(super) const WATCH_TICKS: u32 = 30;
    /// How deep a woken crate may sink below its resting height. With contact recycling off,
    /// which cannot keep a stale solver hint, a woken stack of three sinks 0.011 u as its
    /// contacts compress and a single crate 0.0005 u. 0.02 u (3 mm at 7 u/m) covers that with
    /// margin, while a stale hint lets a crate sink up to the recycle distance (0.35 u).
    pub(super) const SINK_BOUND: f32 = 0.02;
    /// A push well under the shove cap: 6 u/s along x, sliding a resting crate about 0.5 u.
    const PUSH: Vec3 = Vec3::new(CRATE_MASS * 6.0, 0.0, 0.0);

    #[derive(Clone, Copy, Debug)]
    pub(super) enum Floor {
        Terrain,
        Trimesh,
    }

    fn floor_batch(floor: Floor) -> CellColliderBatch {
        match floor {
            Floor::Terrain => ground_batch(),
            Floor::Trimesh => CellColliderBatch {
                terrain: TerrainCollision::Absent,
                objects: vec![object_group(
                    FLOOR_PATH,
                    vec![placement(FLOOR_REF, Vec3::new(100.0, 0.0, -100.0))],
                    false,
                    None,
                )],
                primitives: Vec::new(),
            },
        }
    }

    fn floor_shape() -> PartShape {
        PartShape {
            shape: ColShape::Trimesh {
                vertices: vec![
                    Vec3::new(-50.0, 0.0, -50.0),
                    Vec3::new(-50.0, 0.0, 50.0),
                    Vec3::new(50.0, 0.0, 50.0),
                    Vec3::new(50.0, 0.0, -50.0),
                ],
                indices: vec![[0, 1, 2], [0, 2, 3]],
            },
            node: None,
            joint: None,
            material: 0,
        }
    }

    /// `count` crates stacked on `floor`, each resting on the one below, registered and inside
    /// the dynamic radius but not stepped yet.
    fn stack_on(floor: Floor, count: usize) -> PhysicsContext {
        let mut context = registered_stack(floor, count);
        context.set_physics_center(GROUND_CELL, 2);
        context
    }

    /// As [`stack_on`], but the crates are still frozen: no physics center was set yet.
    fn registered_stack(floor: Floor, count: usize) -> PhysicsContext {
        registered_stack_in(sleeping_context(), floor, count)
    }

    /// `count` crates stacked on `floor` and registered in `context`, still frozen.
    pub(super) fn registered_stack_in(
        mut context: PhysicsContext,
        floor: Floor,
        count: usize,
    ) -> PhysicsContext {
        let mut batch = floor_batch(floor);
        let placements = (0..count)
            .map(|level| {
                placement(
                    &format!("{:06X}:Fallout4.esm", 0x0A_1000 + level),
                    Vec3::new(100.0, rest_y(level), -100.0),
                )
            })
            .collect();
        batch
            .objects
            .push(object_group(CRATE_PATH, placements, true, Some(CRATE_MASS)));
        let baked = bake(
            &batch,
            &[
                (FLOOR_PATH, vec![floor_shape()]),
                (CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)]),
            ],
        );
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context
    }

    fn rest_y(level: usize) -> f32 {
        CRATE_HALF_EXTENT * (2 * level + 1) as f32
    }

    /// The crates bottom-up.
    pub(super) fn stacked_crates(context: &PhysicsContext) -> Vec<RigidBodyHandle> {
        let mut crates: Vec<(RigidBodyHandle, f32)> = context
            .world
            .bodies
            .iter()
            .filter(|(_, body)| body.is_dynamic())
            .map(|(handle, body)| (handle, body.translation().y))
            .collect();
        crates.sort_by(|a, b| a.1.total_cmp(&b.1));
        crates.into_iter().map(|(handle, _)| handle).collect()
    }

    /// The deepest any crate sank below its resting height over `ticks`.
    pub(super) fn deepest_sink(context: &mut PhysicsContext, ticks: u32) -> f32 {
        deepest_sink_with(context, ticks, |context| run_ticks(context, 1))
    }

    /// As [`deepest_sink`], but the world steps every tick, as when something else in it is awake.
    fn deepest_sink_while_the_world_steps(context: &mut PhysicsContext, ticks: u32) -> f32 {
        deepest_sink_with(context, ticks, PhysicsContext::step)
    }

    fn deepest_sink_with(
        context: &mut PhysicsContext,
        ticks: u32,
        advance: impl Fn(&mut PhysicsContext),
    ) -> f32 {
        let crates = stacked_crates(context);
        let mut deepest = 0.0_f32;
        for _ in 0..ticks {
            advance(context);
            for (level, handle) in crates.iter().enumerate() {
                let y = context.world.bodies[*handle].translation().y;
                deepest = deepest.max(rest_y(level) - y);
            }
        }
        deepest
    }

    fn all_asleep(context: &PhysicsContext) -> bool {
        stacked_crates(context)
            .iter()
            .all(|handle| context.world.bodies[*handle].is_sleeping())
    }

    fn scenarios() -> impl Iterator<Item = (Floor, usize)> {
        [Floor::Terrain, Floor::Trimesh]
            .into_iter()
            .flat_map(|floor| [(floor, 1), (floor, STACK_HEIGHT)])
    }

    #[test]
    fn activated_crates_sleep_after_their_contact_pass_without_moving() {
        for (floor, count) in scenarios() {
            let mut context = stack_on(floor, count);

            let sink = deepest_sink(&mut context, WATCH_TICKS);

            assert_eq!(sink, 0.0, "{floor:?}, {count} crate(s)");
            assert!(all_asleep(&context), "{floor:?}, {count} crate(s)");
        }
    }

    /// Wakes the bottom crate; its island should take the rest of the stack along.
    fn wake_the_bottom_crate(context: &mut PhysicsContext) {
        let bottom = stacked_crates(context)[0];
        context.world.wake_up(bottom, true);
    }

    fn none_asleep(context: &PhysicsContext) -> bool {
        stacked_crates(context)
            .iter()
            .all(|handle| !context.world.bodies[*handle].is_sleeping())
    }

    fn crate_x(context: &PhysicsContext) -> f32 {
        context.world.bodies[stacked_crates(context)[0]]
            .translation()
            .x
    }

    #[test]
    fn woken_crates_stay_on_their_support() {
        for (floor, count) in scenarios() {
            let mut context = stack_on(floor, count);
            run_ticks(&mut context, 1);
            wake_the_bottom_crate(&mut context);
            assert!(none_asleep(&context), "the stack wakes together");

            let sink = deepest_sink(&mut context, WATCH_TICKS);

            assert!(
                sink < SINK_BOUND,
                "{floor:?}, {count} crate(s): sank {sink} u"
            );
        }
    }

    #[test]
    fn a_crate_activated_by_a_radius_move_sleeps_after_its_contact_pass_without_moving() {
        let mut context = registered_stack(Floor::Terrain, 1);
        run_ticks(&mut context, 1);
        assert!(
            !context.needs_step(),
            "the frozen crate leaves nothing to step"
        );

        context.set_physics_center(GROUND_CELL, 2);
        let sink = deepest_sink_while_the_world_steps(&mut context, WATCH_TICKS);

        assert_eq!(sink, 0.0);
        assert!(all_asleep(&context));
    }

    #[test]
    fn crates_whose_contact_pass_was_a_fold_sleep_and_stay_on_their_support_when_woken() {
        let mut context = stack_on(Floor::Trimesh, STACK_HEIGHT);
        context.fold();
        run_ticks(&mut context, 1);
        assert!(all_asleep(&context));
        wake_the_bottom_crate(&mut context);

        let sink = deepest_sink(&mut context, WATCH_TICKS);

        assert!(sink < SINK_BOUND, "sank {sink} u");
    }

    #[test]
    fn crates_still_sleep_without_moving_when_another_fold_follows_their_contact_pass() {
        let mut context = stack_on(Floor::Trimesh, STACK_HEIGHT);
        context.fold();
        context.add_cell(FAR_CELL, &ground_batch(), None);
        context.fold();

        run_ticks(&mut context, 1);

        assert!(all_asleep(&context));
        assert_eq!(deepest_sink(&mut context, WATCH_TICKS), 0.0);
    }

    /// How far `PUSH` slides a crate resting on terrain after `before_the_push` ran on its world.
    fn distance_pushed(before_the_push: impl FnOnce(&mut PhysicsContext)) -> f32 {
        let mut context = stack_on(Floor::Terrain, 1);
        before_the_push(&mut context);
        let start = crate_x(&context);
        let handle = stacked_crates(&context)[0];
        context.shove_body(handle, PUSH, None);
        run_ticks(&mut context, WATCH_TICKS);
        crate_x(&context) - start
    }

    fn distance_pushed_after_the_first_step() -> f32 {
        let distance = distance_pushed(|context| run_ticks(context, 1));
        assert!(
            distance > 0.1,
            "the push slides a settled crate ({distance} u)"
        );
        distance
    }

    #[test]
    fn a_crate_pushed_before_its_contact_pass_slides_like_one_pushed_after_it() {
        let after = distance_pushed_after_the_first_step();

        let before = distance_pushed(|_| {});

        assert!(
            (before - after).abs() < 0.05 * after,
            "{before} u vs {after} u"
        );
    }

    #[test]
    fn a_crate_pushed_between_its_fold_contact_pass_and_its_first_step_slides_like_one_pushed_after_it()
     {
        let after = distance_pushed_after_the_first_step();

        let between = distance_pushed(PhysicsContext::fold);

        assert!(
            (between - after).abs() < 0.05 * after,
            "{between} u vs {after} u"
        );
    }

    /// A settled crate woken without resetting its sleep timer, so it is awake and still
    /// sleep-eligible when the next contact pass runs.
    fn awake_crate_with_an_armed_timer() -> (PhysicsContext, RigidBodyHandle) {
        let mut context = stack_on(Floor::Terrain, 1);
        run_ticks(&mut context, 1);
        let handle = stacked_crates(&context)[0];
        context.world.bodies[handle].wake_up(false);
        assert!(
            context.world.bodies[handle]
                .activation()
                .is_eligible_for_sleep()
        );
        (context, handle)
    }

    #[test]
    fn a_resting_body_keeps_its_sleep_timer_through_a_contact_pass() {
        let (mut context, handle) = awake_crate_with_an_armed_timer();

        context.run_contact_pass();

        assert!(
            context.world.bodies[handle]
                .activation()
                .is_eligible_for_sleep()
        );
    }

    #[test]
    fn a_body_pushed_after_it_became_sleep_eligible_loses_its_armed_timer_in_a_contact_pass() {
        let (mut context, handle) = awake_crate_with_an_armed_timer();
        let start = crate_x(&context);
        context.world.bodies[handle].set_linvel(PUSH / CRATE_MASS, false);

        context.run_contact_pass();

        assert!(
            !context.world.bodies[handle]
                .activation()
                .is_eligible_for_sleep()
        );
        run_ticks(&mut context, WATCH_TICKS);
        assert!(
            crate_x(&context) - start > 0.1,
            "the pushed crate slid {} u",
            crate_x(&context) - start
        );
    }

    #[test]
    fn a_body_moving_slower_than_its_sleep_thresholds_keeps_its_velocity_through_a_contact_pass() {
        let (mut context, handle) = awake_crate_with_an_armed_timer();
        let length_unit = context.world.integration_parameters.length_unit;
        let activation = *context.world.bodies[handle].activation();
        let linvel = Vec3::X * 0.5 * activation.normalized_linear_threshold * length_unit;
        let angvel = Vec3::Y * 0.5 * activation.angular_threshold;
        context.world.bodies[handle].set_linvel(linvel, false);
        context.world.bodies[handle].set_angvel(angvel, false);

        context.run_contact_pass();

        let body = &context.world.bodies[handle];
        assert_eq!(body.linvel(), linvel);
        assert_eq!(body.angvel(), angvel);
    }

    /// A resting crate on terrain, and a fixed cuboid inserted later that overlaps the crate's
    /// +x face by `overlap`.
    fn crate_overlapped_by_a_new_collider(overlap: f32) -> PhysicsContext {
        let (mut context, handle) = awake_crate_with_an_armed_timer();
        let at = context.world.bodies[handle].translation();
        context.world.insert_collider(
            ColliderBuilder::cuboid(CRATE_HALF_EXTENT, CRATE_HALF_EXTENT, CRATE_HALF_EXTENT)
                .translation(Vector::new(
                    at.x + 2.0 * CRATE_HALF_EXTENT - overlap,
                    at.y,
                    at.z,
                )),
            None,
        );
        context.dirty = true;
        context
    }

    #[test]
    fn a_resting_body_overlapped_by_a_new_static_collider_is_pushed_out_before_it_sleeps() {
        for overlap in [0.05, 0.3] {
            let mut context = crate_overlapped_by_a_new_collider(overlap);
            let start = crate_x(&context);

            context.fold();
            for _ in 0..WATCH_TICKS {
                context.step();
            }

            let moved_away = start - crate_x(&context);
            assert!(
                moved_away > 0.8 * overlap,
                "overlap {overlap} u: moved away {moved_away} u"
            );
        }
    }
}

/// Why `sanitize_body` no longer sleeps a recovered body by hand.
mod sleeping_by_hand {
    use super::activation_contact_pass::{
        Floor, SINK_BOUND, WATCH_TICKS, deepest_sink, registered_stack_in, stacked_crates,
    };
    use super::*;

    /// The top crate of an awake stack of two after `recover` dealt with it.
    fn sink_after(recover: impl Fn(&mut RigidBody)) -> f32 {
        let mut context = registered_stack_in(wake_context(), Floor::Terrain, 2);
        context.set_physics_center(GROUND_CELL, 2);
        run_ticks(&mut context, 1);
        let top = stacked_crates(&context)[1];
        recover(&mut context.world.bodies[top]);
        deepest_sink(&mut context, WATCH_TICKS)
    }

    #[test]
    fn a_body_slept_by_hand_in_an_awake_island_sinks_into_its_support() {
        let sink = sink_after(RigidBody::sleep);

        assert!(sink > 10.0 * SINK_BOUND, "sank {sink} u");
    }

    #[test]
    fn a_body_recovered_from_a_non_finite_state_stays_on_its_support() {
        let sink = sink_after(|body| {
            let last_good = *body.position();
            body.set_linvel(Vec3::new(f32::NAN, 0.0, 0.0), false);
            sanitize_body(body, last_good);
        });

        assert!(sink < SINK_BOUND, "sank {sink} u");
    }
}

/// What a body that went non-finite does now that `sanitize_body` no longer sleeps it by hand.
/// The audit before a step quarantines a non-finite body and rapier disables one that turns
/// non-finite inside a step, so the recovery runs on the state a step left behind: the test
/// corrupts the body and recovers it between two steps.
mod non_finite_body {
    use super::activation_contact_pass::{Floor, registered_stack_in, stacked_crates};
    use super::*;

    const SETTLE_TICKS: u32 = 600;
    const CRATES: usize = 2;

    fn awake_stack() -> PhysicsContext {
        let mut context = registered_stack_in(wake_context(), Floor::Terrain, CRATES);
        context.set_physics_center(GROUND_CELL, 2);
        run_ticks(&mut context, 1);
        context
    }

    fn assert_every_crate_is_present_finite_and_at_rest_height(context: &PhysicsContext) {
        let crates = stacked_crates(context);
        assert_eq!(crates.len(), CRATES, "a crate left the world");
        for (level, handle) in crates.into_iter().enumerate() {
            let body = &context.world.bodies[handle];
            let rest_y = CRATE_HALF_EXTENT * (2 * level + 1) as f32;
            assert!(
                body.translation().is_finite() && (body.translation().y - rest_y).abs() < 0.1,
                "level {level}: {:?}",
                body.translation()
            );
        }
    }

    fn recover_the_top_crate(context: &mut PhysicsContext, corrupt: impl Fn(&mut RigidBody)) {
        let top = stacked_crates(context)[1];
        let top = &mut context.world.bodies[top];
        let last_good = *top.position();
        corrupt(top);
        sanitize_body(top, last_good);
    }

    fn assert_recovers_and_settles(corrupt: impl Fn(&mut RigidBody)) {
        let mut context = awake_stack();
        recover_the_top_crate(&mut context, corrupt);

        run_ticks(&mut context, SETTLE_TICKS);

        assert_every_crate_is_present_finite_and_at_rest_height(&context);
        assert!(!context.needs_step(), "the recovered stack never settles");
    }

    #[test]
    fn a_stack_whose_top_crate_had_an_infinite_velocity_recovers_and_settles() {
        assert_recovers_and_settles(|body| body.set_linvel(Vec3::INFINITY, false));
        assert_recovers_and_settles(|body| body.set_angvel(Vec3::NEG_INFINITY, false));
    }

    #[test]
    fn a_stack_recovered_every_tick_stays_finite_and_settles_once_the_source_stops() {
        let mut context = awake_stack();
        for _ in 0..30 {
            recover_the_top_crate(&mut context, |body| body.set_linvel(Vec3::NAN, false));
            run_ticks(&mut context, 1);
            assert_every_crate_is_present_finite_and_at_rest_height(&context);
        }

        run_ticks(&mut context, SETTLE_TICKS);

        assert!(!context.needs_step());
    }
}

/// Edges of the contact pass that streaming folds and the pass inside `step()` share.
mod contact_pass_edges {
    use std::collections::HashSet;

    use super::activation_contact_pass::{Floor, registered_stack_in, stacked_crates};
    use super::*;
    use crate::sim::EntityId;
    use crate::sim::physics::test_support::body_probe;

    /// The reference of the bottom crate of [`registered_stack_in`].
    const BOTTOM_OF_STACK_REF: &str = "0A1000:Fallout4.esm";
    const SUPPORTED_REF: &str = "0A2001:Fallout4.esm";
    const DROPPED_AT: Vec3 = Vec3::new(100.0, 12.0, -400.0);

    fn supported() -> EntityId {
        refr_entity_id(SUPPORTED_REF)
    }

    fn crate_batch(at: Vec3) -> (CellColliderBatch, BakedCellColliders) {
        let batch = CellColliderBatch {
            objects: vec![object_group(
                CRATE_PATH,
                vec![placement(SUPPORTED_REF, at)],
                true,
                Some(CRATE_MASS),
            )],
            ..CellColliderBatch::default()
        };
        let baked = bake(&batch, &[(CRATE_PATH, vec![box_shape(CRATE_HALF_EXTENT)])]);
        (batch, baked)
    }

    /// A crate resting on the terrain of `GROUND_CELL` while it belongs to `NEIGHBOUR_CELL`, so
    /// that removing the ground leaves the crate in the world.
    fn crate_over_removable_ground(mut context: PhysicsContext) -> PhysicsContext {
        let (batch, baked) = crate_batch(Vec3::new(100.0, CRATE_HALF_EXTENT, -400.0));
        context.add_cell(GROUND_CELL, &ground_batch(), None);
        context.add_cell(NEIGHBOUR_CELL, &batch, Some(&baked));
        context.set_physics_center(NEIGHBOUR_CELL, 1);
        context
    }

    fn height_of_the_crate(context: &PhysicsContext) -> f32 {
        body_probe(context, supported()).translation.y
    }

    fn assert_the_crate_fell_off_its_support(context: &PhysicsContext) {
        assert!(
            height_of_the_crate(context) < CRATE_HALF_EXTENT - 1.0,
            "hangs at {}",
            height_of_the_crate(context)
        );
    }

    #[test]
    fn an_awake_body_ready_to_sleep_falls_when_a_fold_removes_its_support() {
        let mut context = crate_over_removable_ground(sleeping_context());
        run_ticks(&mut context, 1);
        let handle = context.dyn_bodies[&supported()].handle;
        context.world.bodies[handle].wake_up(false);
        assert!(
            context.world.bodies[handle]
                .activation()
                .is_eligible_for_sleep()
        );

        context.remove_cell(GROUND_CELL);
        context.fold();
        run_ticks(&mut context, 60);

        assert_the_crate_fell_off_its_support(&context);
    }

    #[test]
    fn a_body_added_under_the_id_of_an_activated_one_before_its_pass_is_not_slept_in_the_air() {
        let mut context = crate_over_removable_ground(sleeping_context());
        let (batch, baked) = crate_batch(DROPPED_AT);
        assert!(context.remove_ref(supported()).is_some());
        context
            .add_objects(NEIGHBOUR_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();

        context.fold();
        run_ticks(&mut context, 60);

        assert!(
            height_of_the_crate(&context) < DROPPED_AT.y - 1.0,
            "hangs at {}",
            height_of_the_crate(&context)
        );
    }

    #[test]
    fn a_sleeping_body_falls_when_a_fold_unloads_the_cell_under_it() {
        let mut context = crate_over_removable_ground(sleeping_context());
        run_ticks(&mut context, 1);
        assert!(body_probe(&context, supported()).sleeping);

        context.remove_cell(GROUND_CELL);
        context.fold();
        run_ticks(&mut context, 60);

        assert_the_crate_fell_off_its_support(&context);
    }

    #[test]
    fn a_sleeping_body_falls_when_a_fold_removes_the_body_under_it() {
        let mut context = registered_stack_in(sleeping_context(), Floor::Terrain, 2);
        context.set_physics_center(GROUND_CELL, 2);
        run_ticks(&mut context, 1);
        let top = stacked_crates(&context)[1];
        assert!(context.world.bodies[top].is_sleeping());

        assert!(
            context
                .remove_ref(refr_entity_id(BOTTOM_OF_STACK_REF))
                .is_some()
        );
        context.fold();
        run_ticks(&mut context, 60);

        let height = context.world.bodies[top].translation().y;
        assert!(height < CRATE_HALF_EXTENT + 0.1, "hangs at {height}");
    }

    /// Rapier measures a fresh body's first step from the world origin, so only at the origin does
    /// it see no drift: a timer armed for the new body there would let the island sleep take it
    /// in the air. The crate is placed there for that reason.
    #[test]
    fn a_body_added_under_the_id_of_a_settled_one_before_its_step_is_not_armed_to_sleep_in_the_air()
    {
        let mut context = crate_over_removable_ground(sleeping_context());
        context.fold();
        assert_eq!(
            context.settled_awaiting_step.len(),
            1,
            "the crate waits for its step"
        );
        let (batch, baked) = crate_batch(Vec3::ZERO);
        assert!(context.remove_ref(supported()).is_some());
        context.remove_cell(GROUND_CELL);
        context
            .add_objects(NEIGHBOUR_CELL, &batch, Some(&baked), &HashSet::new())
            .unwrap();

        run_ticks(&mut context, 60);

        assert!(
            height_of_the_crate(&context) < -1.0,
            "hangs at {}",
            height_of_the_crate(&context)
        );
    }
}

/// Which contacts a resting body must still have after a contact pass to keep its armed timer.
mod contact_pass_pairs {
    use rapier3d::prelude::RigidBodyBuilder;

    use super::*;

    /// A slab whose top face is the plane y = 0, `half` wide along x.
    fn support(context: &mut PhysicsContext, x: f32, half: f32) -> ColliderHandle {
        context.world.insert_collider(
            ColliderBuilder::cuboid(half, 0.5, 5.0).translation(Vector::new(x, -0.5, 0.0)),
            None,
        )
    }

    /// One body resting on y = 0 with a unit cube collider at each of `offsets` along x.
    fn body_on_the_plane(context: &mut PhysicsContext, offsets: &[f32]) -> RigidBodyHandle {
        let body = context
            .world
            .insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 0.5, 0.0)));
        for &x in offsets {
            context.world.insert_collider(
                ColliderBuilder::cuboid(0.5, 0.5, 0.5)
                    .translation(Vector::new(x, 0.0, 0.0))
                    .density(1.0),
                Some(body),
            );
        }
        body
    }

    fn arm_for_sleep(context: &mut PhysicsContext, body: RigidBodyHandle) {
        arm_all_for_sleep(context, &[body]);
    }

    /// Steps first and arms afterwards, so that a body armed early does not fall asleep while the
    /// context steps for the next one.
    fn arm_all_for_sleep(context: &mut PhysicsContext, bodies: &[RigidBodyHandle]) {
        for _ in 0..5 {
            context.world.step_with_events(&(), &());
        }
        for &body in bodies {
            let activation = context.world.bodies[body].activation_mut();
            activation.time_since_can_sleep = activation.time_until_sleep;
        }
        context.dirty = true;
    }

    fn is_armed(context: &PhysicsContext, body: RigidBodyHandle) -> bool {
        let rb = &context.world.bodies[body];
        !rb.is_sleeping() && rb.activation().is_eligible_for_sleep()
    }

    #[test]
    fn a_pass_that_changes_no_contact_leaves_the_timer_whatever_the_insertion_order() {
        for support_first in [true, false] {
            for offsets in [&[0.0][..], &[-2.0, 2.0][..]] {
                let mut context = sleeping_context();
                let body;
                if support_first {
                    support(&mut context, 0.0, 10.0);
                    body = body_on_the_plane(&mut context, offsets);
                } else {
                    body = body_on_the_plane(&mut context, offsets);
                    support(&mut context, 0.0, 10.0);
                }
                arm_for_sleep(&mut context, body);

                context.fold();

                assert!(
                    is_armed(&context, body),
                    "support first {support_first}, {} colliders",
                    offsets.len()
                );
            }
        }
    }

    #[test]
    fn a_body_many_others_rest_on_keeps_its_timer_through_a_pass_that_changes_no_contact() {
        let mut context = sleeping_context();
        support(&mut context, 0.0, 10.0);
        let hub = context
            .world
            .insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 0.5, 0.0)));
        context.world.insert_collider(
            ColliderBuilder::cuboid(4.0, 0.5, 4.0).density(1.0),
            Some(hub),
        );
        for x in [-3.0, -1.0, 1.0, 3.0] {
            for z in [-3.0, -1.0, 1.0, 3.0] {
                let resting = context
                    .world
                    .insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(x, 1.5, z)));
                context.world.insert_collider(
                    ColliderBuilder::cuboid(0.5, 0.5, 0.5).density(1.0),
                    Some(resting),
                );
            }
        }
        arm_for_sleep(&mut context, hub);

        context.fold();

        assert!(is_armed(&context, hub));
    }

    #[test]
    fn a_support_replaced_by_another_collider_costs_the_body_its_timer() {
        let mut context = sleeping_context();
        let old = support(&mut context, 0.0, 10.0);
        let body = body_on_the_plane(&mut context, &[0.0]);
        arm_for_sleep(&mut context, body);

        context.world.remove_collider(old);
        support(&mut context, 0.0, 3.0);
        context.fold();

        assert!(!is_armed(&context, body));
    }

    #[test]
    fn losing_one_of_two_supports_to_a_new_collider_costs_the_body_its_timer() {
        let mut context = sleeping_context();
        support(&mut context, -2.0, 1.0);
        let replaced = support(&mut context, 2.0, 1.0);
        let body = body_on_the_plane(&mut context, &[-2.0, 2.0]);
        arm_for_sleep(&mut context, body);

        context.world.remove_collider(replaced);
        support(&mut context, 2.0, 1.0);
        context.fold();

        assert!(!is_armed(&context, body));
    }

    #[test]
    fn only_the_body_that_lost_its_support_loses_its_timer_among_armed_neighbours() {
        let mut context = sleeping_context();
        support(&mut context, -4.0, 1.0);
        let middle_support = support(&mut context, 0.0, 1.0);
        support(&mut context, 4.0, 1.0);
        let bodies = [-4.0, 0.0, 4.0].map(|x| body_on_the_plane(&mut context, &[x]));
        arm_all_for_sleep(&mut context, &bodies);

        context.world.remove_collider(middle_support);
        support(&mut context, 0.0, 1.0);
        context.fold();

        let armed = bodies.map(|body| is_armed(&context, body));
        assert_eq!(armed, [true, false, true]);
    }

    #[test]
    fn two_armed_bodies_resting_on_each_other_keep_their_timers_through_a_pass_that_changes_no_contact()
     {
        let mut context = sleeping_context();
        support(&mut context, 0.0, 10.0);
        let lower = body_on_the_plane(&mut context, &[0.0]);
        let upper = context
            .world
            .insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 1.5, 0.0)));
        context.world.insert_collider(
            ColliderBuilder::cuboid(0.5, 0.5, 0.5).density(1.0),
            Some(upper),
        );
        arm_all_for_sleep(&mut context, &[lower, upper]);

        context.fold();

        assert!(is_armed(&context, lower) && is_armed(&context, upper));
    }
}

/// Attack tests of taking one reference's bodies and colliders out of its cell and back (review
/// of 2a4ac4e..0863723). The ignored ones demonstrate open defects and pass once those are fixed.
mod script_visibility_attack {
    use super::*;
    use crate::sim::physics::test_support::body_probe;

    const WIDGET_PATH: &str = "meshes\\widget.glb";
    const WIDGET_REF: &str = "0F7B01:Test.esm";
    const RIDER_PATH: &str = "meshes\\rider.glb";
    const RIDER_REF: &str = "0F7B02:Test.esm";
    const WIDGET_AT: Vec3 = Vec3::new(120.0, 1.0, -90.0);

    /// The widget alone, as `colliders_of` hands it back when a script shows it again.
    fn widget_only(dynamic: bool) -> (CellColliderBatch, BakedCellColliders) {
        let mut batch = ground_batch();
        batch.terrain = TerrainCollision::Absent;
        batch.objects.push(object_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
            dynamic,
            dynamic.then_some(CRATE_MASS),
        ));
        let baked = bake(&batch, &[(WIDGET_PATH, vec![box_shape(1.0)])]);
        (batch, baked)
    }

    fn cell_with_widget(dynamic: bool) -> PhysicsContext {
        let mut batch = ground_batch();
        batch.objects.push(object_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
            dynamic,
            dynamic.then_some(CRATE_MASS),
        ));
        let baked = bake(&batch, &[(WIDGET_PATH, vec![box_shape(1.0)])]);
        let mut context = wake_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context
    }

    #[test]
    fn hide_show_hide_leaves_the_reference_out_and_its_cell_unloads_clean() {
        for dynamic in [false, true] {
            let mut context = cell_with_widget(dynamic);
            let with_widget = context.collider_count();
            let (batch, baked) = widget_only(dynamic);

            assert!(context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));
            context
                .add_objects(GROUND_CELL, &batch, Some(&baked), &HashSet::new())
                .unwrap();
            let shown = context.collider_count();
            assert!(context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));
            let hidden_again = context.collider_count();
            context.remove_cell(GROUND_CELL);

            assert_eq!(shown, with_widget, "dynamic {dynamic}");
            assert_eq!(hidden_again, with_widget - 1, "dynamic {dynamic}");
            assert_eq!(context.collider_count(), 0, "dynamic {dynamic}");
            assert!(context.dyn_bodies.is_empty());
        }
    }

    /// A moving body resting on a static reference falls when a script disables the reference.
    #[test]
    fn a_body_resting_on_a_removed_static_reference_falls() {
        let mut batch = ground_batch();
        batch.objects.push(object_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
            false,
            None,
        ));
        batch.objects.push(object_group(
            RIDER_PATH,
            vec![placement(RIDER_REF, WIDGET_AT + Vec3::new(0.0, 2.0, 0.0))],
            true,
            Some(CRATE_MASS),
        ));
        let baked = bake(
            &batch,
            &[
                (WIDGET_PATH, vec![box_shape(1.0)]),
                (RIDER_PATH, vec![box_shape(1.0)]),
            ],
        );
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        let rider = refr_entity_id(RIDER_REF);
        run_ticks(&mut context, 200);
        let resting_height = body_probe(&context, rider).translation.y;
        assert!(body_probe(&context, rider).sleeping);

        assert!(context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));
        run_ticks(&mut context, 60);

        assert!(body_probe(&context, rider).translation.y < resting_height - 1.0);
    }

    fn ragdoll_sidecar(dir: &std::path::Path) -> String {
        let sidecar = dir.join("body.col.json");
        std::fs::write(
            &sidecar,
            serde_json::to_vec(&json!({
                "version": 2,
                "bodies": [{
                    "node": "Pelvis", "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
                    "rest": { "t": [0.0, 3.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0] },
                    "shapes": [{ "type": "sphere", "radius": 0.5 }],
                    "node_parent": null,
                }],
                "constraints": [],
            }))
            .unwrap(),
        )
        .unwrap();
        sidecar.to_str().unwrap().to_owned()
    }

    /// The stated limit leaves a ragdoll in the world when its reference is hidden; showing it
    /// must not build a second one whose first is then never removed with its cell.
    #[test]
    fn a_ragdoll_reference_hidden_and_shown_leaves_nothing_behind_when_its_cell_unloads() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = ragdoll_sidecar(dir.path());
        let ragdoll_group = || {
            let mut group = object_group(
                WIDGET_PATH,
                vec![placement(WIDGET_REF, WIDGET_AT)],
                true,
                Some(CRATE_MASS),
            );
            group.ragdoll_sidecar = Some(sidecar.clone());
            group
        };
        let mut batch = ground_batch();
        batch.objects.push(ragdoll_group());
        let baked = bake(&batch, &[(WIDGET_PATH, vec![box_shape(1.0)])]);
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context.step();
        let registered = context.collider_count();
        let shown = CellColliderBatch {
            terrain: TerrainCollision::Absent,
            objects: vec![ragdoll_group()],
            primitives: Vec::new(),
        };

        context.remove_ref_colliders(GROUND_CELL, WIDGET_REF);
        context
            .add_objects(GROUND_CELL, &shown, Some(&baked), &HashSet::new())
            .unwrap();
        context.step();
        let after_show = context.collider_count();
        context.remove_cell(GROUND_CELL);
        // The terrain leaves the world at the next sync of the terrain field.
        context.step();
        let left_behind = context.collider_count();

        assert_eq!(
            (after_show, left_behind),
            (registered, 0),
            "one ragdoll, not two, and nothing outlives its cell"
        );
    }

    // Attack tests of fix round 2 (review of 93ab71f..d0c19e8).

    /// A cell holding a ragdoll reference, stepped once so its ragdoll is in the world.
    fn cell_with_ragdoll(sidecar: &str) -> PhysicsContext {
        let mut group = object_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
            true,
            Some(CRATE_MASS),
        );
        group.ragdoll_sidecar = Some(sidecar.to_owned());
        let mut batch = ground_batch();
        batch.objects.push(group);
        let baked = bake(&batch, &[(WIDGET_PATH, vec![box_shape(1.0)])]);
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context.step();
        context
    }

    /// The ground cell alone, stepped once: what is left once the ragdoll reference is gone.
    fn bare_cell() -> PhysicsContext {
        let batch = ground_batch();
        let baked = bake(&batch, &[]);
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        context.step();
        context
    }

    #[test]
    fn a_hidden_ragdoll_reference_leaves_no_collider_in_the_world_while_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = cell_with_ragdoll(&ragdoll_sidecar(dir.path()));
        let with_ragdoll = context.collider_count();

        assert!(context.remove_ref_colliders(GROUND_CELL, WIDGET_REF));
        context.step();

        assert!(with_ragdoll > bare_cell().collider_count());
        assert_eq!(context.collider_count(), bare_cell().collider_count());
    }

    /// The step the fix added after `remove_cell` in the test above only lets the terrain go: with
    /// the same calls, a cell that never held the ragdoll keeps exactly as many colliders.
    #[test]
    fn right_after_its_cell_unloads_a_shown_ragdoll_reference_leaves_only_what_a_bare_cell_leaves()
    {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = ragdoll_sidecar(dir.path());
        let mut context = cell_with_ragdoll(&sidecar);
        let mut group = object_group(
            WIDGET_PATH,
            vec![placement(WIDGET_REF, WIDGET_AT)],
            true,
            Some(CRATE_MASS),
        );
        group.ragdoll_sidecar = Some(sidecar);
        let shown = CellColliderBatch {
            terrain: TerrainCollision::Absent,
            objects: vec![group],
            primitives: Vec::new(),
        };
        let baked = bake(&shown, &[(WIDGET_PATH, vec![box_shape(1.0)])]);
        let mut bare = bare_cell();

        context.remove_ref_colliders(GROUND_CELL, WIDGET_REF);
        context
            .add_objects(GROUND_CELL, &shown, Some(&baked), &HashSet::new())
            .unwrap();
        context.step();
        context.remove_cell(GROUND_CELL);
        bare.remove_cell(GROUND_CELL);

        assert_eq!(context.collider_count(), bare.collider_count());
    }

    #[test]
    fn a_cell_whose_only_ragdoll_reference_was_removed_owns_no_ragdoll() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = cell_with_ragdoll(&ragdoll_sidecar(dir.path()));

        context.remove_ref_colliders(GROUND_CELL, WIDGET_REF);

        assert!(
            !context
                .ragdolls
                .remove_cell(&mut context.world, GROUND_CELL)
        );
    }

    // Attack tests of fix round 3 (review of 0d7f156..0aecc4d).

    const UPPER_RIDER_REF: &str = "0F7B03:Test.esm";

    /// Two riders stacked on the widget built from `widget` and `shape`, all asleep after they
    /// settled. Returns the riders' resting heights.
    fn sleeping_stack_on(
        widget: ObjectColliderGroup,
        shape: PartShape,
    ) -> (PhysicsContext, [f32; 2]) {
        let mut batch = ground_batch();
        batch.objects.push(widget);
        batch.objects.push(object_group(
            RIDER_PATH,
            vec![
                placement(RIDER_REF, WIDGET_AT + Vec3::new(0.0, 2.0, 0.0)),
                placement(UPPER_RIDER_REF, WIDGET_AT + Vec3::new(0.0, 4.0, 0.0)),
            ],
            true,
            Some(CRATE_MASS),
        ));
        let baked = bake(
            &batch,
            &[
                (WIDGET_PATH, vec![shape]),
                (RIDER_PATH, vec![box_shape(1.0)]),
            ],
        );
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&baked));
        context.set_physics_center(GROUND_CELL, 2);
        run_ticks(&mut context, 200);
        let heights = [RIDER_REF, UPPER_RIDER_REF].map(|rider| {
            let probe = body_probe(&context, refr_entity_id(rider));
            assert!(probe.sleeping, "{rider} settled asleep");
            probe.translation.y
        });
        (context, heights)
    }

    /// A sleeping stack of two falls when a script disables what it rests on, whatever kind of
    /// body or collider that is: static, moving, pinned or an animated (kinematic) part.
    #[test]
    fn a_sleeping_stack_falls_when_its_support_of_any_kind_is_removed() {
        use crate::sim::physics::test_support::pinned_group;
        let at = || vec![placement(WIDGET_REF, WIDGET_AT)];
        let animated_part = PartShape {
            joint: Some(1),
            ..box_shape(1.0)
        };
        let supports = [
            (
                "static",
                object_group(WIDGET_PATH, at(), false, None),
                box_shape(1.0),
            ),
            (
                "moving",
                object_group(WIDGET_PATH, at(), true, Some(CRATE_MASS)),
                box_shape(1.0),
            ),
            ("pinned", pinned_group(WIDGET_PATH, at()), box_shape(1.0)),
            (
                "kinematic",
                object_group(WIDGET_PATH, at(), false, None),
                animated_part,
            ),
        ];
        for (kind, widget, shape) in supports {
            let (mut context, resting) = sleeping_stack_on(widget, shape);

            assert!(
                context.remove_ref_colliders(GROUND_CELL, WIDGET_REF),
                "{kind}"
            );
            run_ticks(&mut context, 60);

            for (rider, rest) in [RIDER_REF, UPPER_RIDER_REF].into_iter().zip(resting) {
                let height = body_probe(&context, refr_entity_id(rider)).translation.y;
                assert!(
                    height < rest - 1.0,
                    "{kind}: {rider} stayed at {height} (rested at {rest})"
                );
            }
        }
    }
}

mod primitive_colliders {
    use super::*;
    use crate::sim::collider_user_data::unpack_grid;
    use crate::sim::collision::PrimitiveCollider;

    const MARKER_REF: &str = "0A7001:Fallout4.esm";
    const BOX_CENTRE: Vec3 = Vec3::new(100.0, 5.0, -100.0);
    const BOX_HALF: Vec3 = Vec3::new(4.0, 2.0, 3.0);

    fn marker_box() -> PrimitiveCollider {
        PrimitiveCollider {
            ref_key: MARKER_REF.to_owned(),
            translation: BOX_CENTRE,
            rotation: Quat::IDENTITY,
            half_extents: BOX_HALF,
        }
    }

    fn marker_only() -> CellColliderBatch {
        CellColliderBatch {
            terrain: TerrainCollision::Absent,
            primitives: vec![marker_box()],
            ..CellColliderBatch::default()
        }
    }

    fn cell_with_marker() -> PhysicsContext {
        let batch = marker_only();
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&bake(&batch, &[])));
        context.set_physics_center(GROUND_CELL, 2);
        context.step();
        context
    }

    fn distance_down_onto_the_box(context: &PhysicsContext) -> Option<f32> {
        let above = BOX_CENTRE + Vec3::Y * 20.0;
        context.static_ray_distance(above, -Vec3::Y, 100.0)
    }

    #[test]
    fn a_marker_box_is_a_static_collider_a_ray_stops_on() {
        let context = cell_with_marker();

        let distance = distance_down_onto_the_box(&context).expect("the ray hits the box");

        assert!((distance - (20.0 - BOX_HALF.y)).abs() < 1e-3, "{distance}");
    }

    #[test]
    fn a_disabled_marker_loses_its_collider_and_an_enable_adds_it_back() {
        let mut context = cell_with_marker();
        let batch = marker_only();

        assert!(context.remove_ref_colliders(GROUND_CELL, MARKER_REF));
        context.step();
        let while_disabled = distance_down_onto_the_box(&context);
        context
            .add_objects(
                GROUND_CELL,
                &batch,
                Some(&bake(&batch, &[])),
                &HashSet::new(),
            )
            .unwrap();
        context.step();

        assert_eq!(while_disabled, None);
        assert!(distance_down_onto_the_box(&context).is_some());
        assert!(!context.remove_ref_colliders(GROUND_CELL, "0A7002:Fallout4.esm"));
    }

    #[test]
    fn a_marker_in_the_skip_set_is_not_built() {
        let batch = marker_only();
        let mut context = sleeping_context();

        context.add_cell_skipping(
            GROUND_CELL,
            &batch,
            Some(&bake(&batch, &[])),
            &HashSet::from([refr_entity_id(MARKER_REF)]),
        );
        context.step();

        assert_eq!(distance_down_onto_the_box(&context), None);
    }

    #[test]
    fn a_box_with_a_non_finite_pose_is_skipped_without_aborting_the_cell() {
        let mut batch = marker_only();
        batch.primitives[0].translation = Vec3::NAN;
        let mut context = sleeping_context();

        context.add_cell(GROUND_CELL, &batch, Some(&bake(&batch, &[])));

        assert_eq!(context.collider_count(), 0);
    }

    fn turned_marker() -> CellColliderBatch {
        let mut batch = marker_only();
        batch.primitives[0].rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        batch
    }

    fn ray_down_beside_the_box(context: &PhysicsContext, offset: Vec3) -> Option<f32> {
        context.static_ray_distance(BOX_CENTRE + offset + Vec3::Y * 20.0, -Vec3::Y, 100.0)
    }

    #[test]
    fn a_turned_marker_box_is_solid_where_it_was_turned_to_and_not_where_it_was() {
        let batch = turned_marker();
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&bake(&batch, &[])));
        context.set_physics_center(GROUND_CELL, 2);
        context.step();
        let along_unturned_x = Vec3::new(BOX_HALF.x - 0.5, 0.0, 0.0);
        let along_unturned_z = Vec3::new(0.0, 0.0, BOX_HALF.z + 0.5);

        assert_eq!(ray_down_beside_the_box(&context, along_unturned_x), None);
        assert!(ray_down_beside_the_box(&context, along_unturned_z).is_some());
    }

    #[test]
    fn a_marker_box_is_attributed_to_its_cell_and_its_reference() {
        let batch = marker_only();
        let mut context = sleeping_context();
        context.add_cell(NEIGHBOUR_CELL, &batch, Some(&bake(&batch, &[])));

        let (_, collider) = context
            .world
            .colliders
            .iter()
            .next()
            .expect("the marker box is the only collider");

        assert_eq!(unpack_grid(collider.user_data), NEIGHBOUR_CELL);
        assert_eq!(unpack_ref(collider.user_data).0, 0x0A_7001);
    }

    #[test]
    fn a_cells_marker_box_leaves_with_its_cell_and_another_cells_box_of_the_same_key_stays() {
        let mut other = marker_only();
        other.primitives[0].translation += Vec3::new(50.0, 0.0, 0.0);
        let batch = marker_only();
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&bake(&batch, &[])));
        context.add_cell(NEIGHBOUR_CELL, &other, Some(&bake(&other, &[])));
        context.set_physics_center(GROUND_CELL, 2);
        let beside_other = Vec3::new(50.0, 0.0, 0.0);

        context.remove_cell(GROUND_CELL);
        context.step();

        assert_eq!(distance_down_onto_the_box(&context), None);
        assert!(ray_down_beside_the_box(&context, beside_other).is_some());
    }

    #[test]
    fn disabling_a_reference_in_one_cell_leaves_the_box_of_the_same_key_in_another() {
        let mut other = marker_only();
        other.primitives[0].translation += Vec3::new(50.0, 0.0, 0.0);
        let batch = marker_only();
        let mut context = sleeping_context();
        context.add_cell(GROUND_CELL, &batch, Some(&bake(&batch, &[])));
        context.add_cell(NEIGHBOUR_CELL, &other, Some(&bake(&other, &[])));
        context.set_physics_center(GROUND_CELL, 2);

        assert!(context.remove_ref_colliders(GROUND_CELL, MARKER_REF));
        context.step();

        assert_eq!(distance_down_onto_the_box(&context), None);
        assert!(ray_down_beside_the_box(&context, Vec3::new(50.0, 0.0, 0.0)).is_some());
    }

    #[test]
    fn unloading_the_cell_removes_the_marker_box() {
        let mut context = cell_with_marker();

        context.remove_cell(GROUND_CELL);

        assert_eq!(context.collider_count(), 0);
    }
}
