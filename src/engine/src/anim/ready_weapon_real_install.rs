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
fn a_hold_holsters_the_drawn_pistol_through_its_graph_and_a_tap_draws_it_again() {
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
    assert_eq!(jittered(&mut sim, HOLSTER_HOLD_SECONDS * 0.8), []);
    ready(&mut sim, false);
    let drawn = jittered(&mut sim, 2.0);
    assert_eq!(drawn, [ActorEvent::WeaponShown]);
    assert_eq!(state_names(&sim), ready_states);
}

const WEAPON_PARTS: [&str; 3] = ["WeaponBolt", "WeaponMagazine", "WeaponTrigger"];

/// Per part, how far its bone strays in the weapon's space (the spread of its position over the frames)
/// while the sim runs jittered frames for `seconds`.
fn part_spread(
    sim: &mut SimWorld,
    skeleton: &crate::anim::skeleton::Skeleton,
    seconds: f32,
) -> Vec<(&'static str, f32)> {
    use glam::{Mat4, Vec3};
    const JITTER: [f32; 5] = [0.8, 1.2, 1.0, 0.9, 1.1];
    let weapon = usize::from(skeleton.index_of("WEAPON").expect("the WEAPON bone"));
    let parts: Vec<_> = WEAPON_PARTS
        .iter()
        .map(|name| {
            (
                *name,
                usize::from(skeleton.index_of(name).expect("a part bone")),
            )
        })
        .collect();
    let mut seen: Vec<Vec<Vec3>> = vec![Vec::new(); parts.len()];
    let (mut local, mut model) = (Vec::new(), vec![Mat4::IDENTITY; skeleton.len()]);
    let mut elapsed = 0.0;
    for jitter in JITTER.iter().cycle() {
        let dt = FIXED_DT * jitter;
        if elapsed + dt > seconds {
            break;
        }
        elapsed += dt;
        sim.tick(dt);
        sim.drain_player_anim_events();
        let pose = sim.player_pose(&mut local).expect("a pose");
        crate::anim::pose::local_to_model(skeleton, pose, &mut model)
            .expect("pose of the skeleton");
        let to_weapon = model[weapon].inverse();
        for (positions, (_, bone)) in seen.iter_mut().zip(&parts) {
            positions.push(to_weapon.transform_point3(model[*bone].w_axis.truncate()));
        }
    }
    parts
        .iter()
        .zip(&seen)
        .map(|((name, _), positions)| {
            let spread = (0..3)
                .map(|axis| {
                    let values = positions.iter().map(|at| at[axis]);
                    values.clone().fold(f32::MIN, f32::max) - values.fold(f32::MAX, f32::min)
                })
                .fold(0.0, f32::max);
            (*name, spread)
        })
        .collect()
}

/// Spread of a part that did not move, in the units of the weapon's space (the 10mm is about 2.5
/// long).
const STILL: f32 = 0.001;
/// The share of a part's travel in the clip that the drawn frames may miss: they sample the clip
/// between its keys.
const TRAVEL_SAMPLING_SHARE: f32 = 0.05;
const DRAW_CLIP: &str = r"Animations\44Pistol\WPNEquip.hkt";
/// The blend of the weapon graph's entry transition (`weapEquip` in `GunBehavior`): the parts
/// move from the unarmed pose's placement into the draw clip's over it.
const DRAW_ENTRY_BLEND_SECONDS: f32 = 0.2;

/// How far the draw clip moves each part, as the spread of its translation keys. The parts hang
/// off the WEAPON joint, so that is also their spread in the weapon's space.
fn travel_in_clip(clip: &super::clip::Clip) -> Vec<(&'static str, f32)> {
    WEAPON_PARTS
        .iter()
        .map(|&name| {
            let keys = clip
                .tracks()
                .iter()
                .find(|track| track.node_name.eq_ignore_ascii_case(name))
                .and_then(|track| track.translation.as_ref());
            let travel = keys.map_or(0.0, |keys| {
                let values = keys.values();
                let min = values
                    .iter()
                    .copied()
                    .fold(glam::Vec3::INFINITY, glam::Vec3::min);
                let max = values
                    .iter()
                    .copied()
                    .fold(glam::Vec3::NEG_INFINITY, glam::Vec3::max);
                (max - min).max_element()
            });
            (name, travel)
        })
        .collect()
}

/// Once the entry blend has ended, each part moves against the weapon during the draw as far as
/// the draw clip moves it, and a part the clip leaves in place stays there: the 10mm's draw slides the bolt and moves neither
/// the magazine nor the trigger.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn drawing_the_pistol_moves_each_part_as_far_as_its_draw_clip_moves_it() {
    let install = Install::open();
    let skeleton = install.skeleton();
    let travel = travel_in_clip(&install.weapon_clip(TEN_MM, DRAW_CLIP));
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    let held = part_spread(&mut sim, &skeleton, 1.0);
    ready(&mut sim, true);
    jittered(&mut sim, HOLSTER_HOLD_SECONDS * 1.2 + 2.0);
    ready(&mut sim, false);
    ready(&mut sim, true);
    ready(&mut sim, false);
    jittered(&mut sim, DRAW_ENTRY_BLEND_SECONDS + FIXED_DT);
    let drawing = part_spread(&mut sim, &skeleton, 2.0);
    eprintln!("travel in the clip {travel:?}, while drawing {drawing:?}");

    assert!(
        held.iter().all(|(_, spread)| *spread < STILL),
        "held ready, the parts keep their place: {held:?}"
    );
    assert!(
        travel.iter().any(|(_, travel)| *travel > STILL),
        "the draw clip moves no part: {travel:?}"
    );
    for ((name, spread), (_, travel)) in drawing.iter().zip(&travel) {
        if *travel <= STILL {
            assert!(*spread < STILL, "drawing, {name} moves by {spread}");
        } else {
            assert!(
                (spread - travel).abs() <= travel * TRAVEL_SAMPLING_SHARE,
                "drawing, {name} moves by {spread}, the clip by {travel}"
            );
        }
    }
}
