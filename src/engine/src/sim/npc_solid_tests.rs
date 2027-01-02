//! The bodies of NPCs as walls to the player, on the real simulation: what stops it, what does
//! not, and what it reports of what it ran into.

use glam::{Vec2, Vec3};

use super::SimWorld;
use super::character_motion::CharacterShape;
use super::npc_body::{NpcBodyId, NpcOrder, PlayerContact};
use super::player::{CENTER_ABOVE_FEET, PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{
    SPAWN_AT, drop_crate, flat_world, hold, position, running, spawned_at, tick,
};

pub(super) const BODY: NpcBodyId = NpcBodyId(5);
const OTHER: NpcBodyId = NpcBodyId(6);
/// The walking capsule of a human NPC: radius and whole length of the `CharacterBumper` of the
/// installed skeleton, in engine units.
pub(super) const NPC_SHAPE: CharacterShape = CharacterShape::upright(12.348, 1.3253);
/// Where the body stands: east of where the player starts, on its line.
const NPC_FEET: Vec3 = Vec3::new(300.0, 0.0, -100.0);
/// The ticks a run from the start to the body takes with margin: the run is about 37 units a second.
const RUN_TICKS: u32 = 300;
const FLOAT_TOLERANCE: f32 = 0.05;

fn hold_width() -> f32 {
    PLAYER_SHAPE.radius() + WALKING_LIMITS.offset + NPC_SHAPE.radius()
}

fn world_with_body_at(feet: Vec3, solid: bool) -> SimWorld {
    let mut sim = flat_world();
    sim.set_solid_npc_bodies(solid);
    sim.spawn_npc_body(BODY, feet, 0.0, NPC_SHAPE, WALKING_LIMITS);
    let mut sim = spawned_at(sim, SPAWN_AT);
    tick(&mut sim, 5);
    sim
}

fn run_east(sim: &mut SimWorld, ticks: u32) {
    hold(sim, running(0.0));
    tick(sim, ticks);
}

/// Runs east one tick at a time until the player runs into a body: what the first report says.
fn first_contact(sim: &mut SimWorld) -> Option<PlayerContact> {
    hold(sim, running(0.0));
    for _ in 0..RUN_TICKS {
        tick(sim, 1);
        if let Some(&contact) = sim.drain_player_contacts().first() {
            return Some(contact);
        }
    }
    None
}

fn horizontal_distance(a: Vec3, b: Vec3) -> f32 {
    Vec2::new(a.x - b.x, a.z - b.z).length()
}

#[test]
fn a_standing_body_stops_the_player_where_the_two_capsules_hold_each_other_apart() {
    let mut sim = world_with_body_at(NPC_FEET, true);
    hold(&mut sim, running(0.0));

    let mut closest = f32::MAX;
    let mut first_blocked_at = None;
    for _ in 0..RUN_TICKS {
        tick(&mut sim, 1);
        let player = position(&sim);
        closest = closest.min(horizontal_distance(player, NPC_FEET));
        if first_blocked_at.is_none() && !sim.drain_player_contacts().is_empty() {
            first_blocked_at = Some(horizontal_distance(player, NPC_FEET));
        }
    }

    let met = first_blocked_at.expect("the player ran into the body");
    let one_step = 0.7;
    assert!(
        (hold_width() - FLOAT_TOLERANCE..hold_width() + one_step).contains(&met),
        "met at {met}, they hold at {}",
        hold_width()
    );
    assert!(
        closest > hold_width() - FLOAT_TOLERANCE,
        "closest {closest}"
    );
    assert_eq!(sim.npc_body_state(BODY).unwrap().feet, NPC_FEET);
}

#[test]
fn the_player_walks_through_bodies_while_they_are_not_solid() {
    let mut sim = world_with_body_at(NPC_FEET, false);

    run_east(&mut sim, RUN_TICKS);

    assert!(position(&sim).x > NPC_FEET.x + 5.0, "{}", position(&sim));
    assert_eq!(sim.drain_player_contacts(), Vec::<PlayerContact>::new());
}

#[test]
fn the_player_slides_round_a_body_it_meets_off_centre_and_keeps_the_gap() {
    let aside = NPC_FEET + Vec3::Z * 2.0;
    let mut sim = world_with_body_at(aside, true);
    hold(&mut sim, running(0.0));

    let mut closest = f32::MAX;
    for _ in 0..RUN_TICKS {
        tick(&mut sim, 1);
        let player = position(&sim);
        closest = closest.min(Vec2::new(player.x - aside.x, player.z - aside.z).length());
    }

    assert!(position(&sim).x > aside.x + 5.0, "{}", position(&sim));
    assert!(
        closest > hold_width() - FLOAT_TOLERANCE,
        "the capsules came {closest} apart, they hold at {}",
        hold_width()
    );
}

#[test]
fn a_body_that_walks_its_own_path_is_not_solid_and_one_that_steps_aside_is() {
    for (solid, stopped) in [(false, false), (true, true)] {
        let mut sim = world_with_body_at(NPC_FEET, true);
        sim.set_npc_order(
            BODY,
            NpcOrder::Move {
                velocity: Vec2::ZERO,
                yaw: 0.0,
                solid,
            },
        );
        tick(&mut sim, 2);

        let contact = first_contact(&mut sim);

        assert_eq!(contact.is_some(), stopped, "solid: {solid}");
    }
}

#[test]
fn the_collider_follows_a_body_that_steps_and_stays_with_one_that_stopped() {
    let mut sim = world_with_body_at(NPC_FEET, true);
    let stepped_to = NPC_FEET.x + 20.0;
    sim.set_npc_order(
        BODY,
        NpcOrder::Move {
            velocity: Vec2::new(40.0, 0.0),
            yaw: 0.0,
            solid: true,
        },
    );
    tick(&mut sim, 30);
    sim.set_npc_order(BODY, NpcOrder::Hold);
    tick(&mut sim, 60);
    let body = sim.npc_body_state(BODY).unwrap();
    assert!((body.feet.x - stepped_to).abs() < 0.5, "{body:?}");

    let contact = first_contact(&mut sim).expect("the player ran into the body");

    assert!(
        (body.feet.x - contact.player_feet.x - hold_width()).abs() < 0.8,
        "met at x = {}, the body stands at {}",
        contact.player_feet.x,
        body.feet.x
    );
}

#[test]
fn a_removed_body_leaves_no_collider_behind() {
    let mut sim = world_with_body_at(NPC_FEET, true);

    assert!(sim.remove_npc_body(BODY));
    tick(&mut sim, 2);
    run_east(&mut sim, RUN_TICKS);

    assert!(position(&sim).x > NPC_FEET.x + 5.0, "{}", position(&sim));
}

#[test]
fn switching_the_setting_changes_what_a_body_that_sleeps_does_to_the_player() {
    let mut sim = world_with_body_at(NPC_FEET, false);
    tick(&mut sim, 60);
    assert_eq!(sim.npc_awake_count(), 0, "the body sleeps");

    sim.set_solid_npc_bodies(true);
    tick(&mut sim, 2);

    assert!(first_contact(&mut sim).is_some());
}

#[test]
fn the_contact_names_the_body_once_with_where_the_player_stood_and_which_way_it_went() {
    let mut sim = world_with_body_at(NPC_FEET, true);
    hold(&mut sim, running(0.0));
    let mut contacts = Vec::new();
    for _ in 0..RUN_TICKS {
        tick(&mut sim, 1);
        contacts.extend(sim.drain_player_contacts());
        if !contacts.is_empty() {
            break;
        }
    }
    tick(&mut sim, 3);

    assert_eq!(contacts.len(), 1, "{contacts:?}");
    let contact = contacts[0];
    assert_eq!(contact.body, BODY);
    assert!(
        (contact.player_feet.x - (NPC_FEET.x - hold_width())).abs() < 0.8,
        "{contact:?}"
    );
    assert!(contact.player_feet.y.abs() < 0.2, "{contact:?}");
    assert!(
        contact.player_velocity.x > 1.0 && contact.player_velocity.y.abs() < 1e-3,
        "the input still asks for the run: {contact:?}"
    );
    assert_eq!(
        sim.drain_player_contacts().len(),
        1,
        "the run goes on against the body"
    );
    assert!(sim.drain_player_contacts().is_empty(), "taken once");
}

#[test]
fn a_contact_with_the_player_nowhere_near_is_not_reported() {
    let mut sim = world_with_body_at(NPC_FEET, true);

    tick(&mut sim, 60);

    assert_eq!(sim.drain_player_contacts(), Vec::<PlayerContact>::new());
}

#[test]
fn a_body_removed_after_the_contact_is_no_longer_reported() {
    let mut sim = world_with_body_at(NPC_FEET, true);
    sim.spawn_npc_body(
        OTHER,
        NPC_FEET + Vec3::Z * 60.0,
        0.0,
        NPC_SHAPE,
        WALKING_LIMITS,
    );
    run_east(&mut sim, RUN_TICKS);

    sim.remove_npc_body(BODY);

    assert_eq!(sim.drain_player_contacts(), Vec::<PlayerContact>::new());
}

#[test]
fn a_body_that_moves_does_not_wake_the_bodies_that_sleep() {
    let mut sim = world_with_body_at(NPC_FEET, true);
    sim.spawn_npc_body(
        OTHER,
        NPC_FEET + Vec3::Z * 80.0,
        0.0,
        NPC_SHAPE,
        WALKING_LIMITS,
    );
    tick(&mut sim, 60);
    assert_eq!(sim.npc_awake_count(), 0);

    sim.set_npc_order(
        BODY,
        NpcOrder::Move {
            velocity: Vec2::new(0.0, 20.0),
            yaw: 0.0,
            solid: true,
        },
    );
    tick(&mut sim, 20);

    assert_eq!(
        sim.npc_awake_count(),
        1,
        "only the body that moves is awake"
    );
}

#[test]
fn a_player_that_falls_onto_a_body_does_not_stand_on_it() {
    for off_centre in [0.0, 0.3, 1.0, 2.5] {
        let mut sim = flat_world();
        sim.set_solid_npc_bodies(true);
        sim.spawn_npc_body(BODY, NPC_FEET, 0.0, NPC_SHAPE, WALKING_LIMITS);
        let mut sim = spawned_at(sim, Vec3::new(NPC_FEET.x + off_centre, 60.0, NPC_FEET.z));

        tick(&mut sim, 240);

        let soles = position(&sim).y - CENTER_ABOVE_FEET;
        assert!(
            soles.abs() < 0.2,
            "{off_centre} off the axis the soles are at {soles}, the body is 12.3 high"
        );
    }
}

#[test]
fn a_player_that_starts_inside_a_body_walks_out_of_it() {
    let mut sim = flat_world();
    sim.set_solid_npc_bodies(true);
    sim.spawn_npc_body(BODY, NPC_FEET, 0.0, NPC_SHAPE, WALKING_LIMITS);
    let mut sim = spawned_at(sim, NPC_FEET + Vec3::new(-1.0, 3.0, 0.0));
    tick(&mut sim, 5);
    let start = position(&sim);

    hold(&mut sim, running(std::f32::consts::PI));
    tick(&mut sim, 90);

    assert!(
        position(&sim).x < start.x - 10.0,
        "{start} -> {}",
        position(&sim)
    );
}

#[test]
fn a_dynamic_prop_passes_through_a_body() {
    let prop_at = NPC_FEET + Vec3::new(0.0, 30.0, 0.0);
    let mut sim = flat_world();
    sim.set_solid_npc_bodies(true);
    sim.spawn_npc_body(BODY, NPC_FEET, 0.0, NPC_SHAPE, WALKING_LIMITS);
    tick(&mut sim, 5);
    let crate_entity = drop_crate(&mut sim, prop_at);

    tick(&mut sim, 240);

    let at = sim.body_translation(crate_entity).unwrap();
    assert!(at.y < 2.0, "the crate rests on the ground, at {at}");
}
