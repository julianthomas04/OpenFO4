//! Which movement type the player's graphs tag, and how fast the player then moves in each
//! direction, checked against a converted installation. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_movement_type -- --ignored --nocapture`.

use glam::{Vec2, Vec3Swizzles};

use super::real_install_self_animation::{Install, TEN_MM, animated_player, player_with_dev_equip};
use crate::sim::commands::PlayerInput;
use crate::sim::test_world::{SPAWN_AT, add_flat_cells_around, spawned_at};
use crate::sim::{FIXED_DT, PlayerMovement, SimCommand, SimWorld};

const HUNTING_RIFLE: &str = "04F46A:Fallout4.esm";
/// Long enough for the graph to settle into the stance the input asks for.
const SETTLE_SECONDS: f32 = 1.0;
const MEASURE_SECONDS: f32 = 1.0;

fn install_movement(install: &Install) -> PlayerMovement {
    let records = install
        .db()
        .get_movement_types()
        .expect("movement types")
        .into_iter()
        .map(|record| record.expect("a readable movement type"))
        .collect::<Vec<_>>();
    PlayerMovement::from_records(&records).with_jump_height_from(install.db())
}

fn run_for(sim: &mut SimWorld, seconds: f32) {
    for _ in 0..(seconds / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
    }
}

/// The player's horizontal speed over one second of `input` (yaw 0), after the graph settled into
/// it, with the movement type the graph tags meanwhile.
fn speed_holding(sim: &mut SimWorld, move_dir: Vec2, crouch: bool) -> (f32, Option<String>) {
    sim.apply(SimCommand::SetPlayerInput(PlayerInput {
        move_dir,
        crouch,
        ..PlayerInput::default()
    }));
    run_for(sim, SETTLE_SECONDS);
    let start = sim.player_debug().pos;
    run_for(sim, MEASURE_SECONDS);
    let travelled = (sim.player_debug().pos - start).xz().length();
    let tagged = sim.player_movement_type().map(str::to_owned);
    sim.apply(SimCommand::SetPlayerInput(PlayerInput {
        crouch,
        ..PlayerInput::default()
    }));
    run_for(sim, SETTLE_SECONDS);
    (travelled / MEASURE_SECONDS, tagged)
}

fn armed(install: &Install, weapon: &str) -> SimWorld {
    let mut sim = player_with_dev_equip(install, weapon).sim;
    sim.set_player_movement(install_movement(install));
    add_flat_cells_around(&mut sim, 1);
    sim
}

/// The record speed in engine units.
fn engine(beth_speed: f32) -> f32 {
    beth_speed * crate::bethesda_space::UNITS_TO_ENGINE
}

fn assert_speeds(what: &str, sim: &mut SimWorld, crouch: bool, expected: (&str, [f32; 4])) {
    let (name, [forward, back, left, right]) = expected;
    for (direction, move_dir, speed) in [
        ("forward", Vec2::Y, forward),
        ("back", -Vec2::Y, back),
        ("left", -Vec2::X, left),
        ("right", Vec2::X, right),
    ] {
        let (measured, tagged) = speed_holding(sim, move_dir, crouch);
        eprintln!("{what} {direction}: {measured:.3} u/s, tag {tagged:?}");
        assert_eq!(tagged.as_deref(), Some(name), "{what} {direction}");
        assert!(
            (measured - engine(speed)).abs() < 0.05,
            "{what} {direction}: {measured} u/s against the record's {}",
            engine(speed)
        );
    }
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_drawn_10mm_runs_as_player_pistol_and_sneaks_as_npc_sneaking() {
    let install = Install::open();
    let mut sim = armed(&install, TEN_MM);
    assert_speeds(
        "10mm run",
        &mut sim,
        false,
        ("PlayerPistol", [359.54, 270.0, 359.54, 359.54]),
    );
    assert_speeds(
        "10mm sneak",
        &mut sim,
        true,
        ("NPCSneaking", [205.0, 205.0, 205.0, 205.0]),
    );
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_drawn_hunting_rifle_runs_as_npc_gun() {
    let install = Install::open();
    let mut sim = armed(&install, HUNTING_RIFLE);
    assert_speeds(
        "rifle run",
        &mut sim,
        false,
        ("NPCGun", [359.54, 270.0, 359.54, 359.54]),
    );
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn unarmed_the_graph_tags_nothing_standing_and_npc_sneaking_sneaking() {
    let install = Install::open();
    let mut sim = spawned_at(animated_player(&install), SPAWN_AT);
    sim.set_player_movement(install_movement(&install));
    add_flat_cells_around(&mut sim, 1);
    let (run, tagged) = speed_holding(&mut sim, -Vec2::Y, false);
    eprintln!("unarmed run back: {run:.3} u/s, tag {tagged:?}");
    assert_eq!(tagged, None);
    assert!((run - engine(372.98)).abs() < 0.05, "{run}");
    let (sneak, tagged) = speed_holding(&mut sim, -Vec2::Y, true);
    eprintln!("unarmed sneak back: {sneak:.3} u/s, tag {tagged:?}");
    assert_eq!(tagged.as_deref(), Some("NPCSneaking"));
    assert!((sneak - engine(205.0)).abs() < 0.05, "{sneak}");
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_holstered_10mm_leaves_the_tag_to_the_unarmed_graph() {
    let install = Install::open();
    let mut sim = armed(&install, TEN_MM);
    sim.apply(SimCommand::SetWeaponDrawn(false));
    run_for(&mut sim, SETTLE_SECONDS * 3.0);
    let states = sim.player_active_states().map(<[_]>::to_vec);
    let (run, tagged) = speed_holding(&mut sim, Vec2::Y, false);
    eprintln!("holstered run forward: {run:.3} u/s, tag {tagged:?}, states {states:?}");
    assert_eq!(tagged, None);
    assert!((run - engine(372.98)).abs() < 0.05, "{run}");
}
