//! Footsteps of the player moving in every direction on the real first-person graphs:
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_footsteps -- --ignored --nocapture`.

use glam::Vec2;

use super::real_install_self_animation::{Install, TEN_MM, animated_player, player_with_dev_equip};
use crate::footsteps::FootTag;
use crate::sim::commands::PlayerInput;
use crate::sim::test_world::add_flat_cells_around;
use crate::sim::test_world::{SPAWN_AT, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld};

const SECONDS: f32 = 4.0;

fn steps(sim: &mut SimWorld, move_dir: Vec2, crouch: bool) -> Vec<(f32, FootTag)> {
    const JITTER: [f32; 5] = [0.8, 1.2, 1.0, 0.9, 1.1];
    sim.apply(SimCommand::SetPlayerInput(PlayerInput {
        move_dir,
        crouch,
        ..PlayerInput::default()
    }));
    let (mut found, mut elapsed) = (Vec::new(), 0.0);
    for jitter in JITTER.iter().cycle() {
        let dt = FIXED_DT * jitter;
        if elapsed + dt > SECONDS {
            break;
        }
        elapsed += dt;
        sim.tick(dt);
        found.extend(sim.drain_footsteps().into_iter().map(|e| (elapsed, e.tag)));
    }
    sim.apply(SimCommand::SetPlayerInput(PlayerInput::default()));
    for _ in 0..120 {
        sim.tick(FIXED_DT);
    }
    sim.drain_footsteps();
    found
}

/// Every direction steps left and right in turn as often as forward, standing and crouched.
fn assert_steps_like_forward(sim: &mut SimWorld, label: &str) {
    for crouch in [false, true] {
        let forward = steps(sim, Vec2::new(0.0, 1.0), crouch);
        assert!(forward.len() >= 8, "{label} forward: {forward:?}");
        for (name, dir) in [
            ("back", Vec2::new(0.0, -1.0)),
            ("left", Vec2::new(-1.0, 0.0)),
            ("right", Vec2::new(1.0, 0.0)),
        ] {
            let found = steps(sim, dir, crouch);
            assert!(
                found.windows(2).all(|pair| pair[0].1 != pair[1].1),
                "{label} {name} crouch={crouch} does not alternate: {found:?}"
            );
            assert!(
                found.len().abs_diff(forward.len()) <= 1,
                "{label} {name} crouch={crouch}: {found:?} against forward {forward:?}"
            );
        }
    }
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn moving_back_and_sideways_steps_at_the_forward_cadence_with_the_pistol_ready() {
    let install = Install::open();
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    add_flat_cells_around(&mut sim, 2);
    assert_steps_like_forward(&mut sim, "pistol");
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn moving_back_and_sideways_steps_at_the_forward_cadence_unarmed() {
    let install = Install::open();
    let mut sim = spawned_at(animated_player(&install), SPAWN_AT);
    for _ in 0..360 {
        sim.tick(FIXED_DT);
    }
    add_flat_cells_around(&mut sim, 2);
    assert_steps_like_forward(&mut sim, "unarmed");
}
