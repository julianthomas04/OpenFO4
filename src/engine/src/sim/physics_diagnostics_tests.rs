//! The `physics-contact` diagnostics, observed through `SimWorld`.

use glam::Vec2;

use super::test_world::{
    CRATE_AT, LIGHT_MASS, SPAWN_AT, crate_prop, crate_state, hold, spawned_at, tick, world_with,
};
use super::{PlayerInput, PlayerMovement, SimWorld};

#[test]
fn physics_diagnostics_count_only_unheld_fixed_steps() {
    use crate::diag::test_support::{infos, only, with_config};
    use crate::diag::{Channel, DiagnosticsConfig};
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        super::EyeHeights::default(),
        super::WorldClock::fixture(),
    );
    {
        let _guard = with_config(DiagnosticsConfig::default());
        assert_eq!(infos(|| sim.tick(super::FIXED_DT)), [] as [String; 0]);
    }
    let _guard = with_config(only(Channel::PhysicsContact));
    let lines = infos(|| sim.tick(super::FIXED_DT));
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("physics-player: step=2 "));
    sim.set_fold_hold(true);
    assert_eq!(infos(|| sim.tick(super::FIXED_DT)), [] as [String; 0]);
    sim.set_fold_hold(false);
    sim.pipboy.open = true;
    assert!(sim.world_paused());
    assert_eq!(infos(|| sim.tick(super::FIXED_DT)), [] as [String; 0]);
    sim.pipboy.open = false;
    let lines = infos(|| sim.tick(super::FIXED_DT));
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("physics-player: step=3 "));
}

#[test]
fn physics_diagnostics_do_not_change_player_or_body_state() {
    use crate::diag::test_support::{infos, only, with_config};
    use crate::diag::{Channel, DiagnosticsConfig};
    let make = || spawned_at(world_with(&[crate_prop(CRATE_AT, LIGHT_MASS)]), SPAWN_AT);
    let (mut off, mut on) = (make(), make());
    let mut saw_contact = false;
    for step in 0..60 {
        let input = PlayerInput {
            move_dir: if step < 20 { Vec2::Y } else { Vec2::ZERO },
            ..PlayerInput::default()
        };
        hold(&mut off, input);
        hold(&mut on, input);
        {
            let _guard = with_config(DiagnosticsConfig::default());
            assert_eq!(infos(|| off.tick(super::FIXED_DT)), [] as [String; 0]);
        }
        {
            let _guard = with_config(only(Channel::PhysicsContact));
            let lines = infos(|| on.tick(super::FIXED_DT));
            saw_contact |= lines
                .iter()
                .any(|line| line.starts_with("physics-contact:"));
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.starts_with("physics-player:"))
                    .count(),
                1
            );
        }
        assert_eq!(off.player.pos, on.player.pos);
        assert_eq!(off.player.horizontal_vel, on.player.horizontal_vel);
        let a = crate_state(&off);
        let b = crate_state(&on);
        assert_eq!(a.translation, b.translation);
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.linvel, b.linvel);
        assert_eq!(a.angvel, b.angvel);
        assert_eq!(a.sleeping, b.sleeping);
    }
    assert!(saw_contact);
}

#[test]
fn physics_diagnostics_report_feet_after_movement() {
    use crate::diag::Channel;
    use crate::diag::physics_contact::player_line;
    use crate::diag::test_support::{infos, only, with_config};

    let mut sim = spawned_at(world_with(&[]), SPAWN_AT);
    hold(
        &mut sim,
        PlayerInput {
            move_dir: Vec2::Y,
            ..PlayerInput::default()
        },
    );
    tick(&mut sim, 10);
    let before = sim.player.pos;
    let _guard = with_config(only(Channel::PhysicsContact));
    let lines = infos(|| sim.tick(super::FIXED_DT));
    assert_ne!(sim.player.pos, before);
    let expected = player_line(0, super::player::soles_below(sim.player.pos));
    assert_eq!(
        lines[0].split_once(" feet=").unwrap().1,
        expected.split_once(" feet=").unwrap().1
    );
}
