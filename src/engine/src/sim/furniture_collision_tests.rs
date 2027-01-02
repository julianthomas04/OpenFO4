//! The player and the collision of the furniture they occupy: the seat leaves the body where its
//! point puts it, inside that furniture's collision, while everything else still collides.

use glam::Vec3;

use super::player::{OFFSET, RADIUS};
use super::test_world::{
    Prop, add_cell_later, add_props_later, position, prop_box, prop_ref_key, tick, world_with,
};
use super::{CENTER_ABOVE_FEET, SimCommand, SimWorld};

pub(super) const SEAT: Vec3 = Vec3::new(200.0, 0.0, -100.0);
pub(super) const ELSEWHERE: Vec3 = Vec3::new(150.0, 3.0, -100.0);
/// A seat in the cell below the one the player starts in.
const LATE_CELL: (i32, i32) = (0, 1);
const LATE_SEAT: Vec3 = Vec3::new(200.0, 0.0, -500.0);
/// The first prop index of whatever enters the world after the world was built.
const LATE_FIRST_INDEX: usize = 10;
pub(super) const SETTLE_TICKS: u32 = 60;
/// How long the seated body is held before it is read.
const HELD_SPAN_TICKS: u32 = 360;
pub(super) const SAME_PLACE: f32 = 1.0e-3;
/// The engine's own standing tolerance on a height: 0.01 engine units.
const HEIGHT_BOX: f32 = 1.0e-2;
/// How deep the furniture's side reaches into a capsule at the seat.
pub(super) const OVERLAP: f32 = 1.0;
/// How deep the marker lies below the top of the floor slab under it.
const SEAT_BELOW_FLOOR: f32 = 1.0;
const SEAT_ABOVE_THE_GROUND: f32 = 0.3;
/// Far enough above the ground that a second of fall would show.
const SEAT_HIGH_ABOVE_THE_GROUND: f32 = 20.0;
/// The controller's gap and its rest jitter on flat ground.
const GROUND_CONTACT: f32 = 0.1;

/// A box beside `seat` whose face lies `gap` from the capsule standing there; a negative gap
/// reaches into the capsule.
pub(super) fn wall_beside(seat: Vec3, gap: f32) -> Prop {
    let half = Vec3::new(2.0, 6.0, 2.0);
    let face = seat.x + RADIUS + gap;
    prop_box(
        "meshes\\furniture.glb",
        Vec3::new(face + half.x, half.y, seat.z),
        half,
    )
}

/// A box beside the seat that reaches `OVERLAP` into a capsule standing on it.
pub(super) fn overlapping_the_seat() -> Prop {
    wall_beside(SEAT, -OVERLAP)
}

/// A box whose top lies `SEAT_BELOW_FLOOR` above the feet point of the seat, like the floor shell
/// the console's marker lies inside; a box because test props are boxes.
pub(super) fn slab_over_the_seat() -> Prop {
    let half = Vec3::new(20.0, 5.0, 20.0);
    prop_box(
        "meshes\\floor.glb",
        Vec3::new(SEAT.x, SEAT.y + SEAT_BELOW_FLOOR - half.y, SEAT.z),
        half,
    )
}

/// Furniture with no collision in the way of `seat`: the reference a player occupies.
fn furniture_beside(seat: Vec3) -> Prop {
    prop_box(
        "meshes\\other.glb",
        Vec3::new(seat.x, 6.0, seat.z + 50.0),
        Vec3::new(2.0, 6.0, 2.0),
    )
}

pub(super) fn far_away() -> Prop {
    furniture_beside(SEAT)
}

pub(super) fn centre_on(feet: Vec3) -> Vec3 {
    feet + Vec3::Y * CENTER_ABOVE_FEET
}

fn horizontal_gap(sim: &SimWorld, feet: Vec3) -> f32 {
    let at = position(sim);
    (at.x - feet.x).hypot(at.z - feet.z)
}

/// The player placed elsewhere, then seated as the furniture activation seats them: the teleport
/// to the seat point, then the occupancy of `furniture` when given.
fn seated(props: &[Prop], furniture: Option<usize>, seat: Vec3) -> SimWorld {
    let mut sim = world_with(props);
    sim.apply(SimCommand::SpawnPlayer { pos: ELSEWHERE });
    tick(&mut sim, 2);
    sim.apply(SimCommand::TeleportPlayer { pos: seat });
    if let Some(index) = furniture {
        sim.apply(SimCommand::SitInFurniture {
            reference: prop_ref_key(index),
        });
    }
    sim
}

#[test]
fn a_player_inside_collision_of_furniture_they_do_not_occupy_is_pushed_out() {
    let mut sim = seated(&[overlapping_the_seat()], None, SEAT);

    tick(&mut sim, SETTLE_TICKS);

    assert!(
        position(&sim).x < SEAT.x - OVERLAP + SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_seated_player_inside_the_collision_of_the_occupied_furniture_stays_on_the_seat() {
    let mut sim = seated(&[overlapping_the_seat()], Some(0), SEAT);

    tick(&mut sim, SETTLE_TICKS);

    assert!(
        position(&sim).distance(centre_on(SEAT)) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_seated_player_whose_marker_lies_inside_the_collision_of_another_reference_stays_on_the_marker_in_x_and_y()
 {
    let mut sim = seated(&[overlapping_the_seat(), far_away()], Some(1), SEAT);

    tick(&mut sim, SETTLE_TICKS);
    let after_a_second = horizontal_gap(&sim, SEAT);
    tick(&mut sim, HELD_SPAN_TICKS);

    assert!(after_a_second <= SAME_PLACE, "{}", position(&sim));
    assert!(
        horizontal_gap(&sim, SEAT) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_seated_body_below_a_floor_slab_stays_at_the_marker_height() {
    let mut sim = seated(&[slab_over_the_seat(), far_away()], Some(1), SEAT);

    tick(&mut sim, HELD_SPAN_TICKS);

    assert!(
        (position(&sim).y - centre_on(SEAT).y).abs() <= HEIGHT_BOX,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_collider_that_arrives_while_the_placement_waits_does_not_move_the_seated_body() {
    let mut sim = world_with(&[]);
    sim.apply(SimCommand::SpawnPlayer { pos: ELSEWHERE });
    tick(&mut sim, 2);
    sim.apply(SimCommand::TeleportPlayer { pos: LATE_SEAT });
    sim.apply(SimCommand::SitInFurniture {
        reference: prop_ref_key(LATE_FIRST_INDEX + 1),
    });
    tick(&mut sim, SETTLE_TICKS);
    assert!(
        sim.player.pending_spawn.is_some(),
        "the placement did not wait for its cell"
    );

    add_cell_later(
        &mut sim,
        LATE_CELL,
        &[
            wall_beside(LATE_SEAT, -OVERLAP),
            furniture_beside(LATE_SEAT),
        ],
        LATE_FIRST_INDEX,
    );
    tick(&mut sim, HELD_SPAN_TICKS);

    assert!(
        sim.player.pending_spawn.is_none(),
        "the cell never placed the player"
    );
    assert!(
        horizontal_gap(&sim, LATE_SEAT) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_collider_that_arrives_after_the_placement_does_not_move_the_seated_body() {
    let mut sim = seated(&[far_away()], Some(0), SEAT);
    tick(&mut sim, SETTLE_TICKS);
    assert!(
        horizontal_gap(&sim, SEAT) <= SAME_PLACE,
        "{}",
        position(&sim)
    );

    add_props_later(&mut sim, &[overlapping_the_seat()], LATE_FIRST_INDEX);
    tick(&mut sim, HELD_SPAN_TICKS);

    assert!(
        horizontal_gap(&sim, SEAT) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_collider_inside_the_skin_and_outside_the_capsule_does_not_move_the_seated_body() {
    let mut sim = seated(
        &[wall_beside(SEAT, OFFSET / 2.0), far_away()],
        Some(1),
        SEAT,
    );

    tick(&mut sim, HELD_SPAN_TICKS);

    assert!(
        position(&sim).distance(centre_on(SEAT)) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_standing_player_with_a_collider_inside_the_skin_and_outside_the_capsule_is_not_pushed() {
    let mut sim = seated(&[wall_beside(SEAT, OFFSET / 2.0)], None, SEAT);

    tick(&mut sim, SETTLE_TICKS);

    assert!(
        horizontal_gap(&sim, SEAT) <= SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_collider_that_arrives_later_pushes_a_standing_player_out() {
    let mut sim = seated(&[far_away()], None, SEAT);
    tick(&mut sim, SETTLE_TICKS);

    add_props_later(&mut sim, &[overlapping_the_seat()], LATE_FIRST_INDEX);
    tick(&mut sim, SETTLE_TICKS);

    assert!(
        position(&sim).x < SEAT.x - OVERLAP + SAME_PLACE,
        "{}",
        position(&sim)
    );
}

#[test]
fn leaving_the_furniture_ends_its_exemption_and_the_push_out_returns() {
    let mut sim = seated(&[overlapping_the_seat()], Some(0), SEAT);
    tick(&mut sim, SETTLE_TICKS);

    sim.apply(SimCommand::LeaveFurniture);
    tick(&mut sim, SETTLE_TICKS);

    assert!(
        position(&sim).x < SEAT.x - OVERLAP + SAME_PLACE,
        "{}",
        position(&sim)
    );
}

fn vertical_speed(sim: &SimWorld) -> f32 {
    sim.player_debug().vertical_vel
}

#[test]
fn a_seated_body_keeps_its_height_with_nothing_beneath_it() {
    let raised = SEAT + Vec3::Y * SEAT_HIGH_ABOVE_THE_GROUND;
    let mut sim = seated(&[far_away()], Some(0), raised);

    tick(&mut sim, SETTLE_TICKS);

    assert_eq!(position(&sim), centre_on(raised));
}

#[test]
fn a_seated_body_leaves_without_vertical_speed_and_falls_from_the_first_step_after_the_leave() {
    let raised = SEAT + Vec3::Y * SEAT_HIGH_ABOVE_THE_GROUND;
    let mut sim = seated(&[far_away()], Some(0), raised);
    tick(&mut sim, SETTLE_TICKS);
    let speed_at_the_leave = vertical_speed(&sim);

    sim.apply(SimCommand::LeaveFurniture);
    tick(&mut sim, 1);

    assert!(
        speed_at_the_leave.abs() <= f32::EPSILON,
        "{speed_at_the_leave}"
    );
    assert!(vertical_speed(&sim) < 0.0, "{}", vertical_speed(&sim));
    assert!(position(&sim).y < centre_on(raised).y, "{}", position(&sim));
}

#[test]
fn a_body_placed_on_a_seat_it_no_longer_occupies_falls_to_the_ground() {
    let raised = SEAT + Vec3::Y * SEAT_HIGH_ABOVE_THE_GROUND;
    let mut sim = seated(&[far_away()], Some(0), raised);
    sim.apply(SimCommand::LeaveFurniture);

    tick(&mut sim, SETTLE_TICKS);

    assert!(
        position(&sim).distance(centre_on(SEAT)) <= GROUND_CONTACT,
        "{}",
        position(&sim)
    );
}

#[test]
fn a_seat_stands_the_feet_on_its_point_where_a_bare_teleport_snaps_them_down() {
    let raised = SEAT + Vec3::Y * SEAT_ABOVE_THE_GROUND;
    let mut sat = seated(&[far_away()], Some(0), raised);
    let mut teleported = seated(&[far_away()], None, raised);

    tick(&mut sat, 1);
    tick(&mut teleported, 1);

    assert_eq!(position(&sat), centre_on(raised));
    assert!(
        position(&teleported).y < centre_on(raised).y - SEAT_ABOVE_THE_GROUND + SAME_PLACE,
        "{}",
        position(&teleported)
    );
}

/// Two reads, a second apart, of a body that has been left alone since: the second is where it
/// rests.
fn rest_position(sim: &mut SimWorld) -> Vec3 {
    tick(sim, SETTLE_TICKS);
    let first = position(sim);
    tick(sim, SETTLE_TICKS);
    assert!(
        position(sim).distance(first) <= SAME_PLACE,
        "still moving: {first} then {}",
        position(sim)
    );
    position(sim)
}

#[test]
fn a_foreign_wall_pushes_the_player_out_after_the_seat_ends() {
    let mut sim = seated(&[overlapping_the_seat(), far_away()], Some(1), SEAT);
    tick(&mut sim, SETTLE_TICKS);

    sim.apply(SimCommand::LeaveFurniture);
    let rest = rest_position(&mut sim);

    assert!(rest.x < SEAT.x - OVERLAP + SAME_PLACE, "{rest}");
}

#[test]
fn a_player_leaving_a_seat_inside_a_floor_slab_rests_on_the_slab_where_they_were() {
    let mut sim = seated(&[slab_over_the_seat(), far_away()], Some(1), SEAT);
    tick(&mut sim, SETTLE_TICKS);
    let at_the_leave = position(&sim);

    sim.apply(SimCommand::LeaveFurniture);
    let rest = rest_position(&mut sim);

    let on_the_slab = centre_on(SEAT + Vec3::Y * SEAT_BELOW_FLOOR);
    assert!((rest.y - on_the_slab.y).abs() <= HEIGHT_BOX, "{rest}");
    assert!(
        (rest.x - at_the_leave.x).hypot(rest.z - at_the_leave.z) <= SAME_PLACE,
        "{at_the_leave} then {rest}"
    );
}

#[test]
fn a_body_displaced_during_the_exit_is_released_where_it_is_not_where_the_marker_is() {
    let displaced = SEAT + Vec3::new(0.0, 0.0, -10.0);
    let mut sim = seated(&[far_away()], Some(0), SEAT);
    tick(&mut sim, SETTLE_TICKS);
    sim.apply(SimCommand::BeginFurnitureExit);
    sim.apply(SimCommand::TeleportPlayer { pos: displaced });
    tick(&mut sim, SETTLE_TICKS);

    sim.apply(SimCommand::LeaveFurniture);
    let rest = rest_position(&mut sim);

    assert!(horizontal_gap(&sim, displaced) <= SAME_PLACE, "{rest}");
}

fn placement_lines(props: &[Prop], furniture: usize) -> Vec<String> {
    let log = crate::audio::test_support::SharedBuffer::default();
    let _capture = log.capture("openfo4::sim::player=debug");
    let mut sim = seated(props, Some(furniture), SEAT);

    tick(&mut sim, SETTLE_TICKS);

    log.drain()
        .lines()
        .filter(|line| line.contains("sim: placed in furniture"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_placement_in_furniture_logs_the_further_colliders_the_capsule_overlaps() {
    let lines = placement_lines(&[overlapping_the_seat(), far_away()], 1);

    assert_eq!(lines.len(), 1, "{lines:?}");
    let listed = format!("as well: [{:?}]", prop_ref_key(0));
    assert!(lines[0].contains(&listed), "{lines:?}");
}

#[test]
fn the_placement_in_furniture_logs_an_empty_list_and_furniture_without_loaded_colliders() {
    let lines = placement_lines(&[], 0);

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("as well: []"), "{lines:?}");
    assert!(lines[0].contains("colliders: None"), "{lines:?}");
}

#[test]
fn tiny_furniture_clip_steps_do_not_push_out_of_a_foreign_slab() {
    let limit = super::mover_scene::ZERO_DESIRED;
    let at_limit = Vec3::X * limit;
    assert_eq!(at_limit.length(), limit);
    let mut boundary = seated(&[slab_over_the_seat(), far_away()], Some(1), SEAT);
    tick(&mut boundary, 2);
    let start = boundary.player.pos;
    boundary
        .player
        .slide_by(&mut boundary.physics, at_limit, super::FIXED_DT);
    assert_eq!(
        boundary.player.pos.to_array().map(f32::to_bits),
        start.to_array().map(f32::to_bits)
    );

    let mut free = seated(&[far_away()], Some(0), SEAT + Vec3::Y * 20.0);
    tick(&mut free, 2);
    let start = free.player.pos;
    free.player
        .slide_by(&mut free.physics, Vec3::Y * limit * 2.0, super::FIXED_DT);
    assert!(free.player.pos.y > start.y);

    let mut failures = Vec::new();
    for size in [1.0e-5, 1.0e-7] {
        for direction in [Vec3::Y, -Vec3::Y, Vec3::X] {
            let mut sim = seated(&[slab_over_the_seat(), far_away()], Some(1), SEAT);
            tick(&mut sim, 2);
            let start = sim.player.pos;
            let delta = direction * size;
            for _ in 0..60 {
                sim.player
                    .slide_by(&mut sim.physics, delta, super::FIXED_DT);
            }
            let moved = sim.player.pos - start;
            if moved.length() > (delta * 60.0).length() {
                failures.push((size, direction, moved));
            }
        }
    }
    assert!(failures.is_empty(), "clip steps exceeded: {failures:?}");
}

#[test]
fn furniture_clip_step_above_controller_limit_still_moves() {
    let mut sim = seated(&[far_away()], Some(0), SEAT + Vec3::Y * 20.0);
    tick(&mut sim, 2);
    let start = sim.player.pos;
    for _ in 0..60 {
        sim.player
            .slide_by(&mut sim.physics, Vec3::Y * 1.1e-5, super::FIXED_DT);
    }
    let distance = sim.player.pos.y - start.y;
    // At this height the spacing is 2^-19; each addition rounds by at most half a ULP.
    let tolerance = 60.0 * f32::EPSILON * 16.0 / 2.0;
    assert!((distance - 60.0 * 1.1e-5).abs() <= tolerance, "{distance}");
    assert_eq!(sim.player.pos.x, start.x);
    assert_eq!(sim.player.pos.z, start.z);
}
