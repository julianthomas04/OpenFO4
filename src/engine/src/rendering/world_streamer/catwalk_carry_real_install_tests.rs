//! What the extending catwalk of the Vault 111 gear door (reference 0330C3) does to a player who
//! stands on the ledge in the path of the tip, with the converted collision of `Vault111Cryo` on
//! kinematic bodies in a real `SimWorld`. Ignored by default (needs an installation).
//!
//! The original game lifts that player onto the deck (K3b and K3br of the carry captures). The
//! door's `Stage2` clip is played by name through the animation runtime the cells use, the
//! stand-in for the behaviour graph's `stage2` event until behaviour graphs merge.

use std::collections::HashMap;

use glam::Vec3;

use super::real_install::interior_cell;
use crate::anim::AnimationRig;
use crate::bethesda_space;
use crate::rendering::animated_objects::{AnimatedObjectEvent, AnimatedObjects};
use crate::sim::primitive_collision_real_install_tests::{
    LEDGE_MARKER, ORIGINAL_LEDGE_FEET_Z, controller_gap, marker_top,
};
use crate::sim::{
    CENTER_ABOVE_FEET, EntityId, EyeHeights, FIXED_DT, PlayerMovement, SimCommand, SimWorld,
    WorldClock, refr_entity_id,
};

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const GEAR_DOOR: &str = "0330C3:Fallout4.esm";
const EXTENSION_CLIP: &str = "Stage2";
/// The joints whose collision children are the catwalk plates.
const PLATE_JOINTS: [&str; 3] = ["b_WalkWay01", "b_Walkway02", "b_WalkWay03"];

/// Measured in the original game (K3b): x and y of the player on the ledge, the feet height it
/// settled at, and the feet height it was lifted to.
const LEDGE_SPOT: [f32; 2] = [-4440.71, -282.0];
const ORIGINAL_DECK_FEET_Z: f32 = 56.89;

/// Bethesda units: travel per step at or below this is contact jitter.
const REST_JITTER: f32 = 0.05;
const MAX_REST_TICKS: u32 = 120;
const MAX_COLLIDER_TICKS: u32 = 600;
/// A ray this long reaches every surface of the cell from any height inside it.
const PROBE_REACH: f32 = 10_000.0;

#[derive(Debug, PartialEq)]
enum Outcome {
    LiftedOntoDeck,
    LeftOnLedge,
    PushedAlongLedge,
    EmbeddedInSurface,
    Airborne,
}

struct Row {
    seconds: f32,
    feet: Vec3,
    grounded: bool,
}

struct Catwalk {
    sim: SimWorld,
    objects: AnimatedObjects,
    door: EntityId,
    plate_joints: Vec<u16>,
    last_plate_poses: HashMap<u16, Vec3>,
    /// The most any plate's body moved between two frames.
    plate_step: f32,
    ledge_top: f32,
}

impl Catwalk {
    fn in_vault_111_cryo() -> Self {
        let mut cell = interior_cell(VAULT_111_CRYO);
        let ledge_top = marker_top(&cell.colliders, LEDGE_MARKER);
        let door = refr_entity_id(GEAR_DOOR);
        let index = cell
            .animated_refs
            .iter()
            .position(|refr| refr.entity == door)
            .unwrap_or_else(|| panic!("the cell has no animated object for {GEAR_DOOR}"));
        let gear_door = cell.animated_refs.swap_remove(index);
        let plate_joints = plate_joints(&gear_door.rig);

        let mut sim = SimWorld::new(
            PlayerMovement::default(),
            EyeHeights::default(),
            WorldClock::fixture(),
        );
        sim.apply(SimCommand::SetInteriorMode(true));
        sim.apply(SimCommand::AddCellColliders {
            grid: (0, 0),
            batch: cell.colliders,
            baked: Some(cell.baked_colliders),
        });
        sim.apply(SimCommand::SetPhysicsCenter {
            grid: (0, 0),
            radius: 1,
        });
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![AnimatedObjectEvent::Added(gear_door)]);
        for command in objects.take_kinematic_releases() {
            sim.apply(command);
        }
        Self {
            sim,
            objects,
            door,
            plate_joints,
            last_plate_poses: HashMap::new(),
            plate_step: 0.0,
            ledge_top,
        }
    }

    /// One render frame as the game runs it: the playing clips advance, the kinematic bodies are
    /// aimed at their poses, the sim ticks one fixed step.
    fn frame(&mut self) {
        self.objects.tick(FIXED_DT);
        let poses = self.objects.kinematic_poses();
        if !poses.is_empty() {
            self.sim.set_kinematic_poses(poses);
        }
        for pose in poses
            .iter()
            .filter(|pose| self.plate_joints.contains(&pose.joint))
        {
            if let Some(before) = self.last_plate_poses.insert(pose.joint, pose.translation) {
                self.plate_step = self.plate_step.max(before.distance(pose.translation));
            }
        }
        self.sim.tick(FIXED_DT);
    }

    fn feet(&self) -> Vec3 {
        let centre = self.sim.player_debug().pos;
        bethesda_space::position_from_engine(centre - Vec3::Y * CENTER_ABOVE_FEET)
    }

    /// The height of the first surface straight below `above`, whatever kinematic body or static
    /// collider it belongs to; the player is passed through.
    fn surface_below(&self, above: Vec3) -> Option<f32> {
        let origin = bethesda_space::position_to_engine(above.x, above.y, above.z);
        let distance = self
            .sim
            .static_ray_distance(origin, Vec3::NEG_Y, PROBE_REACH)?;
        Some(bethesda_space::position_from_engine(origin - Vec3::Y * distance).z)
    }

    /// Ticks until the player stands and moves no further than contact jitter between two steps;
    /// false when it does not within `max_ticks`.
    fn comes_to_rest(&mut self, max_ticks: u32) -> bool {
        let mut previous = self.feet();
        for _ in 0..max_ticks {
            self.frame();
            let feet = self.feet();
            if self.sim.player_debug().grounded && feet.distance(previous) <= REST_JITTER {
                return true;
            }
            previous = feet;
        }
        false
    }

    fn outcome(&self, start: Vec3, ledge_top: f32) -> Outcome {
        let feet = self.feet();
        let head = feet + Vec3::Z * EyeHeights::default().standing();
        let surface = self
            .surface_below(head)
            .unwrap_or_else(|| panic!("no surface below the player at {feet}"));
        let tolerance = self.plate_step;
        if feet.z < surface - tolerance {
            Outcome::EmbeddedInSurface
        } else if feet.z > surface + tolerance {
            Outcome::Airborne
        } else if surface > ledge_top + tolerance {
            Outcome::LiftedOntoDeck
        } else if feet.truncate().distance(start.truncate()) > tolerance {
            Outcome::PushedAlongLedge
        } else {
            Outcome::LeftOnLedge
        }
    }
}

fn plate_joints(rig: &AnimationRig) -> Vec<u16> {
    PLATE_JOINTS
        .iter()
        .map(|wanted| {
            let index = rig
                .asset
                .skeleton
                .names()
                .iter()
                .position(|joint| joint.eq_ignore_ascii_case(wanted))
                .unwrap_or_else(|| panic!("the gear door has no joint {wanted}"));
            u16::try_from(index).expect("joint indexes fit the kinematic pose's u16")
        })
        .collect()
}

fn print_rows(rows: &[Row]) {
    println!(
        "{:>7} {:>10} {:>10} {:>8} grounded",
        "seconds", "x", "y", "z"
    );
    for row in rows {
        println!(
            "{:>7.1} {:>10.2} {:>10.2} {:>8.2} {}",
            row.seconds, row.feet.x, row.feet.y, row.feet.z, row.grounded
        );
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn with_stage2_played_by_name_as_the_graph_stand_in_a_player_in_the_tip_path_ends_on_the_deck() {
    let mut catwalk = Catwalk::in_vault_111_cryo();
    let ledge_top = catwalk.ledge_top;
    let mut collision_ready = false;
    for _ in 0..MAX_COLLIDER_TICKS {
        catwalk.frame();
        if catwalk
            .surface_below(Vec3::new(
                LEDGE_SPOT[0],
                LEDGE_SPOT[1],
                ORIGINAL_DECK_FEET_Z,
            ))
            .is_some()
        {
            collision_ready = true;
            break;
        }
    }
    assert!(
        collision_ready,
        "no collision below the ledge after {MAX_COLLIDER_TICKS} ticks"
    );

    let spot = Vec3::new(LEDGE_SPOT[0], LEDGE_SPOT[1], ledge_top);
    catwalk.sim.apply(SimCommand::SpawnPlayer {
        pos: bethesda_space::position_to_engine(spot.x, spot.y, spot.z),
    });
    assert!(
        catwalk.comes_to_rest(MAX_REST_TICKS),
        "the player did not come to rest on the ledge within {MAX_REST_TICKS} steps"
    );
    let start = catwalk.feet();
    assert!(
        (start.z - ledge_top).abs() <= controller_gap(),
        "the player rests at {start}, marker box top {ledge_top}, controller gap {}; original feet {:.2} and {:.2} were {:.2} and {:.2} above the box top (cause unknown)",
        controller_gap(),
        ORIGINAL_LEDGE_FEET_Z[0],
        ORIGINAL_LEDGE_FEET_Z[1],
        ORIGINAL_LEDGE_FEET_Z[0] - ledge_top,
        ORIGINAL_LEDGE_FEET_Z[1] - ledge_top
    );
    println!(
        "ledge feet {:.2}, marker top {ledge_top:.2}; original feet {:.2} and {:.2} were {:.2} and {:.2} above the box top (cause unknown)",
        start.z,
        ORIGINAL_LEDGE_FEET_Z[0],
        ORIGINAL_LEDGE_FEET_Z[1],
        ORIGINAL_LEDGE_FEET_Z[0] - ledge_top,
        ORIGINAL_LEDGE_FEET_Z[1] - ledge_top
    );

    let clip = catwalk
        .objects
        .play_named(catwalk.door, EXTENSION_CLIP)
        .unwrap_or_else(|error| panic!("{error}"));
    let frames_per_second = (1.0 / FIXED_DT).round() as u32;
    let frame_limit = (clip.length / FIXED_DT).ceil() as u32 + 1;
    let mut rows = vec![Row {
        seconds: 0.0,
        feet: start,
        grounded: true,
    }];
    let mut frames = 0;
    while catwalk.objects.is_playing(catwalk.door) {
        assert!(
            frames < frame_limit,
            "{EXTENSION_CLIP} of {} s still plays after {frames} frames",
            clip.length
        );
        catwalk.frame();
        frames += 1;
        if frames % frames_per_second == 0 {
            rows.push(Row {
                seconds: frames as f32 * FIXED_DT,
                feet: catwalk.feet(),
                grounded: catwalk.sim.player_debug().grounded,
            });
        }
    }
    let at_rest = catwalk.comes_to_rest(MAX_REST_TICKS);
    rows.push(Row {
        seconds: (frames + 1) as f32 * FIXED_DT,
        feet: catwalk.feet(),
        grounded: catwalk.sim.player_debug().grounded,
    });

    let outcome = catwalk.outcome(start, ledge_top);
    let end = catwalk.feet();
    print_rows(&rows);
    println!(
        "{EXTENSION_CLIP} of {:.2} s, plates move at most {:.2} units per step; ledge top {ledge_top:.2}; \
         the player started at {start}, ended at {end}, at rest: {at_rest}; outcome {outcome:?}; \
         the original lifted the player to z {ORIGINAL_DECK_FEET_Z}, y unchanged",
        clip.length, catwalk.plate_step
    );

    assert_eq!(
        outcome,
        Outcome::LiftedOntoDeck,
        "the player ended at {end}, the original's ended at z {ORIGINAL_DECK_FEET_Z}"
    );
    assert!(
        (end.y - start.y).abs() <= catwalk.plate_step,
        "the catwalk moves along x only, the player's y went from {} to {}",
        start.y,
        end.y
    );
}
