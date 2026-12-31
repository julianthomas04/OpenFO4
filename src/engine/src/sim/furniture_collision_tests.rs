//! The player and the collision of the furniture they occupy: the seat leaves the body where its
//! point puts it, inside that furniture's collision, while everything else still collides.

use glam::Vec3;

use super::test_world::{Prop, position, prop_box, prop_ref_key, tick, world_with};
use super::{CENTER_ABOVE_FEET, SimCommand, SimWorld};

const SEAT: Vec3 = Vec3::new(200.0, 0.0, -100.0);
const ELSEWHERE: Vec3 = Vec3::new(150.0, 3.0, -100.0);
const SETTLE_TICKS: u32 = 60;
const SAME_PLACE: f32 = 1.0e-3;
/// How deep the furniture's side reaches into a capsule at the seat.
const OVERLAP: f32 = 1.0;
const SEAT_ABOVE_THE_GROUND: f32 = 0.3;
/// Far enough above the ground that a second of fall would show.
const SEAT_HIGH_ABOVE_THE_GROUND: f32 = 20.0;
/// The controller's gap and its rest jitter on flat ground.
const GROUND_CONTACT: f32 = 0.1;

/// A box beside the seat that reaches `OVERLAP` into a capsule standing on it.
fn overlapping_the_seat() -> Prop {
    let half = Vec3::new(2.0, 6.0, 2.0);
    let face = SEAT.x + super::player::RADIUS - OVERLAP;
    prop_box(
        "meshes\\furniture.glb",
        Vec3::new(face + half.x, half.y, SEAT.z),
        half,
    )
}

fn far_away() -> Prop {
    prop_box(
        "meshes\\other.glb",
        Vec3::new(SEAT.x, 6.0, SEAT.z + 50.0),
        Vec3::new(2.0, 6.0, 2.0),
    )
}

fn centre_on(feet: Vec3) -> Vec3 {
    feet + Vec3::Y * CENTER_ABOVE_FEET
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
fn a_seated_player_inside_the_collision_of_other_furniture_is_still_pushed_out() {
    let mut sim = seated(&[overlapping_the_seat(), far_away()], Some(1), SEAT);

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
