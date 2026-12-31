//! A commanded move of the player through the scene of the character mover: what a collider next
//! to or inside the capsule does to it, and what a seated body inside a floor does under a table
//! that moves it. The moves are those the furniture clip's consumer makes (`scene`, then `sweep`).

use glam::Vec3;
use rapier3d::prelude::RigidBodySet;

use super::FIXED_DT;
use super::character_motion::{CharacterMotion, OccupiedFurniture};
use super::furniture_collision_tests::{
    SAME_PLACE, SEAT, centre_on, overlapping_the_seat, slab_over_the_seat, wall_beside,
};
use super::physics::PhysicsContext;
use super::physics::test_support::{GROUND_CELL, ground_batch};
use super::player::{OFFSET, PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{Prop, cell_with_props};

/// How far a commanded move reaches: well past the skin, short of a wall's far side.
const COMMANDED_LENGTH: f32 = 5.0 * OFFSET;
/// How far past the skin the wall that must stop a move still lies.
const BEYOND_THE_SKIN: f32 = 4.0 * OFFSET;
/// What the table of the furniture clip moves the seated body by over the printed second.
const TABLE_TRAVEL: f32 = 0.5;
const TABLE_TICKS: u32 = 60;
const PRINTED_TICKS: [u32; 6] = [1, 2, 5, 10, 30, 60];

fn world_with_props(props: &[Prop]) -> PhysicsContext {
    let (batch, baked) = cell_with_props(ground_batch(), props, 0);
    let mut physics = PhysicsContext::new();
    physics.add_cell(GROUND_CELL, &batch, Some(&baked));
    physics.step();
    physics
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
