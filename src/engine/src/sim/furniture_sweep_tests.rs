//! A commanded move of the player through the scene of the character mover: what a collider next
//! to or inside the capsule does to it, and what a seated body inside a floor does under a table
//! that moves it. The moves are those the furniture clip's consumer makes (`scene`, then `sweep`).

use glam::Vec3;
use rapier3d::prelude::RigidBodySet;

use super::FIXED_DT;
use super::character_motion::{CharacterMotion, OccupiedFurniture};
use super::collision::{CellColliderBatch, TERRAIN_QUAD_UNITS, TerrainColliderSpec};
use super::furniture_collision_tests::{
    SAME_PLACE, SEAT, centre_on, overlapping_the_seat, slab_over_the_seat, wall_beside,
};
use super::physics::PhysicsContext;
use super::physics::test_support::{GROUND_CELL, ground_batch, terrain_mut};
use super::player::{OFFSET, PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{Prop, cell_with_props, prop_box, prop_ref_key};

/// How far a commanded move reaches: well past the skin, short of a wall's far side.
const COMMANDED_LENGTH: f32 = 5.0 * OFFSET;
/// How far past the skin the wall that must stop a move still lies.
const BEYOND_THE_SKIN: f32 = 4.0 * OFFSET;
/// What the table of the furniture clip moves the seated body by over the printed second.
const TABLE_TRAVEL: f32 = 0.5;
const TABLE_TICKS: u32 = 60;
const PRINTED_TICKS: [u32; 6] = [1, 2, 5, 10, 30, 60];

fn world_with_props(props: &[Prop]) -> PhysicsContext {
    world_with_ground(ground_batch(), props)
}

fn world_with_ground(ground: CellColliderBatch, props: &[Prop]) -> PhysicsContext {
    let (batch, baked) = cell_with_props(ground, props, 0);
    let mut physics = PhysicsContext::new();
    physics.add_cell(GROUND_CELL, &batch, Some(&baked));
    physics.step();
    physics
}

fn clip_query_world(props: &[Prop]) -> PhysicsContext {
    let mut ground = ground_batch();
    // Keep the enlarged capsule clear of the individual terrain triangles so tangent
    // contacts at their seams do not mask the obstacle under test.
    *terrain_mut(&mut ground) = TerrainColliderSpec::flat(-OFFSET);
    world_with_ground(ground, props)
}

fn player_motion() -> CharacterMotion {
    CharacterMotion::new(PLAYER_SHAPE, WALKING_LIMITS)
}

fn seated_motion() -> CharacterMotion {
    let mut motion = player_motion();
    motion.occupy_furniture(Some(OccupiedFurniture { colliders: None }));
    motion
}

fn sweep_through_the_scene(
    motion: &CharacterMotion,
    physics: &PhysicsContext,
    start: Vec3,
    delta: Vec3,
) -> Vec3 {
    let no_bodies = RigidBodySet::new();
    let scene = motion.scene(physics, None, &no_bodies);
    motion
        .sweep(&scene, start, delta, FIXED_DT)
        .effective
        .translation
}

/// The sweep of a seated body through the scene of the player's own step: the colliders its
/// capsule overlaps at `start` are left out of it.
fn sweep_through_the_set_bearing_scene(
    motion: &CharacterMotion,
    physics: &PhysicsContext,
    start: Vec3,
    delta: Vec3,
) -> Vec3 {
    let no_bodies = RigidBodySet::new();
    let overlapped = motion.colliders_overlapped_while_occupying(physics, None, &no_bodies, start);
    let scene = motion.scene_exempting(physics, None, &no_bodies, &overlapped);
    motion
        .sweep(&scene, start, delta, FIXED_DT)
        .effective
        .translation
}

fn commanded_toward_a_wall_at(gap: f32) -> f32 {
    let physics = world_with_props(&[wall_beside(SEAT, gap)]);
    let moved = sweep_through_the_set_bearing_scene(
        &seated_motion(),
        &physics,
        centre_on(SEAT),
        Vec3::X * COMMANDED_LENGTH,
    );
    moved.x
}

#[test]
fn a_collider_outside_the_skin_still_stops_a_commanded_move() {
    let moved = commanded_toward_a_wall_at(BEYOND_THE_SKIN);

    assert!(
        (moved - (BEYOND_THE_SKIN - OFFSET)).abs() <= 2.0 * SAME_PLACE,
        "{moved}"
    );
}

#[test]
fn a_wall_inside_the_skin_still_stops_a_commanded_move() {
    let moved = commanded_toward_a_wall_at(OFFSET / 2.0);

    assert!(moved <= SAME_PLACE, "{moved}");
}

#[test]
fn an_overlapped_wall_still_blocks_a_commanded_sweep_into_it_through_scene() {
    let physics = world_with_props(&[overlapping_the_seat()]);

    let moved = sweep_through_the_scene(
        &seated_motion(),
        &physics,
        centre_on(SEAT),
        Vec3::X * COMMANDED_LENGTH,
    );

    assert!(moved.x <= SAME_PLACE, "{moved}");
}

fn seated_in_the_slab() -> (CharacterMotion, PhysicsContext) {
    (seated_motion(), world_with_props(&[slab_over_the_seat()]))
}

/// Prints what the mover does each tick to a body seated inside the slab while a table asks for
/// `per_tick`: where the body is against what the table alone adds up to. Decides nothing.
fn print_the_body_in_the_slab_under_a_table(name: &str, per_tick: Vec3) {
    let (motion, physics) = seated_in_the_slab();
    let start = centre_on(SEAT);
    let mut at = start;
    for tick in 1..=TABLE_TICKS {
        at += sweep_through_the_scene(&motion, &physics, at, per_tick);
        if PRINTED_TICKS.contains(&tick) {
            let table = per_tick * tick as f32;
            println!(
                "{name} tick {tick}: body moved {} table {} difference {}",
                at - start,
                table,
                at - start - table
            );
        }
        assert!(at.is_finite(), "{name} tick {tick}: {at}");
    }
}

#[test]
fn print_a_seated_body_inside_a_floor_slab_under_a_lift_table() {
    print_the_body_in_the_slab_under_a_table(
        "lift table",
        Vec3::Y * (TABLE_TRAVEL / TABLE_TICKS as f32),
    );
}

#[test]
fn print_a_seated_body_inside_a_floor_slab_under_a_horizontal_table() {
    print_the_body_in_the_slab_under_a_table(
        "horizontal table",
        Vec3::X * (TABLE_TRAVEL / TABLE_TICKS as f32),
    );
}

#[test]
fn clip_query_is_free_across_level_floor_triangles() {
    let physics = clip_query_world(&[]);
    let motion = player_motion();
    let no_bodies = RigidBodySet::new();
    let scene = motion.scene(&physics, None, &no_bodies);
    let start = centre_on(SEAT);
    let end = start + Vec3::Z * (3.0 * TERRAIN_QUAD_UNITS);

    assert!(motion.clip_step_is_free(&scene, start, end));
    assert!(motion.clip_step_is_free(&scene, end, end));
    let floor = CharacterMotion::clip_floor_height(&scene, end).expect("level floor");
    assert!((floor + OFFSET).abs() <= SAME_PLACE, "{floor}");
    let empty = PhysicsContext::new();
    assert_eq!(
        CharacterMotion::clip_floor_height(&motion.scene(&empty, None, &no_bodies), start),
        None
    );
}

fn low_step(radius_with_offset: f32, height: f32) -> (Prop, f32) {
    let edge_x = SEAT.x + 2.0 * radius_with_offset;
    let half = Vec3::new(
        4.0 * radius_with_offset,
        height / 2.0,
        4.0 * radius_with_offset,
    );
    (
        prop_box(
            "meshes\\step.glb",
            Vec3::new(edge_x + half.x, half.y, SEAT.z),
            half,
        ),
        edge_x,
    )
}

fn check_clip_step_contact(direction: Vec3) {
    let motion = player_motion();
    let radius = motion.footprint();
    let height = radius / 2.0;
    let (step, edge_x) = low_step(radius, height);
    let physics = clip_query_world(&[step]);
    let no_bodies = RigidBodySet::new();
    let scene = motion.scene(&physics, None, &no_bodies);
    let start = centre_on(SEAT);
    let edge_distance = (edge_x - start.x) / direction.x;
    let reach = (radius.powi(2) - (radius - height).powi(2)).sqrt();
    let expected = edge_distance - reach / direction.x;
    let free = |distance| motion.clip_step_is_free(&scene, start, start + direction * distance);
    let (mut lower, mut upper) = (0.0, edge_distance);
    assert!(free(lower) && !free(upper));
    while upper - lower > SAME_PLACE / 4.0 {
        let middle = f32::midpoint(lower, upper);
        if free(middle) {
            lower = middle;
        } else {
            upper = middle;
        }
    }
    let found = f32::midpoint(lower, upper);
    println!("clip query along {direction}: calculated {expected}, found {found}");
    assert!(
        (found - expected).abs() <= SAME_PLACE,
        "{found} vs {expected}"
    );
}

#[test]
fn clip_query_meets_a_low_step_at_the_capsules_rounded_reach() {
    check_clip_step_contact(Vec3::X);
}

#[test]
fn clip_query_meets_a_low_step_at_the_projected_reach_on_a_diagonal() {
    check_clip_step_contact((Vec3::X + Vec3::Z).normalize());
}

#[test]
fn clip_query_hits_a_wall_beside_the_path_only_within_the_capsules_reach() {
    let motion = player_motion();
    let no_bodies = RigidBodySet::new();
    let end = centre_on(SEAT);
    let approach = (Vec3::X + Vec3::Z) * (2.0 * motion.footprint());
    let start = end - approach;
    for (gap, free) in [(OFFSET - SAME_PLACE, false), (OFFSET + SAME_PLACE, true)] {
        let physics = clip_query_world(&[wall_beside(SEAT, gap)]);
        let scene = motion.scene(&physics, None, &no_bodies);
        assert_eq!(
            motion.clip_step_is_free(&scene, start, end),
            free,
            "gap {gap}"
        );
    }
}

#[test]
fn clip_queries_see_the_step_except_while_the_player_occupies_it() {
    let mut motion = player_motion();
    let radius = motion.footprint();
    let height = radius / 2.0;
    let (step, edge_x) = low_step(radius, height);
    let physics = clip_query_world(&[step]);
    let no_bodies = RigidBodySet::new();
    let start = centre_on(SEAT);
    let end = Vec3::new(edge_x + radius, start.y, start.z);
    let colliders = physics
        .packed_ref_key(&prop_ref_key(0))
        .expect("step collider");

    for (occupancy, free, expected_floor) in [
        (None, false, height),
        (
            Some(OccupiedFurniture {
                colliders: Some(colliders),
            }),
            true,
            -OFFSET,
        ),
        (None, false, height),
    ] {
        motion.occupy_furniture(occupancy);
        let scene = motion.scene(&physics, None, &no_bodies);
        assert_eq!(motion.clip_step_is_free(&scene, start, end), free);
        let floor = CharacterMotion::clip_floor_height(&scene, end).expect("floor under body");
        assert!(
            (floor - expected_floor).abs() <= SAME_PLACE,
            "{floor} vs {expected_floor}"
        );
    }
}
