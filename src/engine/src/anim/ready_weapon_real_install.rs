//! The Ready/Reload key on the real first-person graphs: `OPENFO4_INSTALL_DIR=<install> cargo test
//! --lib ready_weapon_real_install -- --ignored`.

use super::actor::ActorEvent;
use super::real_install_self_animation::{Install, TEN_MM, player_with_dev_equip, state_names};
use crate::sim::ready_weapon::HOLSTER_HOLD_SECONDS;
use crate::sim::{FIXED_DT, SimCommand, SimWorld};

/// Frames of 60 Hz with a jitter of up to 20 %, over `seconds` of frame time.
fn jittered(sim: &mut SimWorld, seconds: f32) -> Vec<ActorEvent> {
    const JITTER: [f32; 5] = [0.8, 1.2, 1.0, 0.9, 1.1];
    let (mut events, mut elapsed) = (Vec::new(), 0.0);
    for jitter in JITTER.iter().cycle() {
        let dt = FIXED_DT * jitter;
        if elapsed + dt > seconds {
            return events;
        }
        elapsed += dt;
        sim.tick(dt);
        events.extend(sim.drain_player_anim_events());
    }
    unreachable!("the cycle never ends")
}

fn ready(sim: &mut SimWorld, pressed: bool) {
    sim.apply(SimCommand::ReadyWeapon { pressed });
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_hold_holsters_the_drawn_pistol_through_its_graph_and_a_press_draws_it_again() {
    let install = Install::open();
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    let ready_states = state_names(&sim);

    ready(&mut sim, true);
    assert_eq!(jittered(&mut sim, HOLSTER_HOLD_SECONDS * 0.8), []);
    ready(&mut sim, false);
    assert_eq!(jittered(&mut sim, 1.0), [], "a tap does nothing");
    assert_eq!(state_names(&sim), ready_states);

    ready(&mut sim, true);
    let holstered = jittered(&mut sim, HOLSTER_HOLD_SECONDS * 1.2 + 2.0);
    ready(&mut sim, false);
    assert_eq!(holstered, [ActorEvent::WeaponHidden]);
    assert_ne!(state_names(&sim), ready_states, "the unarmed graph runs");

    ready(&mut sim, true);
    let drawn = jittered(&mut sim, 2.0);
    ready(&mut sim, false);
    assert_eq!(drawn, [ActorEvent::WeaponShown]);
    assert_eq!(state_names(&sim), ready_states);
}
