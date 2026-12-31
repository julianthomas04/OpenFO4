//! What the extending catwalk of the Vault 111 gear door (reference 0330C3) does to a player who
//! stands on the ledge in the path of the tip, with the converted collision of `Vault111Cryo` on
//! kinematic bodies in a real `SimWorld`. Ignored by default (needs an installation).
//!
//! The original game lifts that player onto the deck (K3b and K3br of the carry captures). The
//! door runs its behavior graph, which the `Stage2` event sets going.

use std::collections::HashMap;

use glam::Vec3;

use super::moving_cell_harness::{MAX_COLLIDER_TICKS, MAX_REST_TICKS, MovingCell, take_animated};
use super::real_install::interior_cell;
use crate::anim::AnimationRig;
use crate::bethesda_space;
use crate::sim::primitive_collision_real_install_tests::{
    LEDGE_MARKER, ORIGINAL_LEDGE_FEET_Z, controller_gap, marker_top,
};
use crate::sim::{EntityId, EyeHeights, FIXED_DT, KinematicPose, SimCommand, refr_entity_id};

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const GEAR_DOOR: &str = "0330C3:Fallout4.esm";
const EXTENSION_EVENT: &str = "Stage2";
/// The state the door's graph reaches when the `Stage2` clip has played to its end.
const EXTENDED_STATE: &str = "stage3State";
/// The joints whose collision children are the catwalk plates.
const PLATE_JOINTS: [&str; 3] = ["b_WalkWay01", "b_Walkway02", "b_WalkWay03"];

/// Measured in the original game (K3b): x and y of the player on the ledge, the feet height it
/// settled at, and the feet height it was lifted to.
const LEDGE_SPOT: [f32; 2] = [-4440.71, -282.0];
const ORIGINAL_DECK_FEET_Z: f32 = 56.89;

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

/// How far the plates' kinematic bodies move between two frames.
struct PlateTracker {
    joints: Vec<u16>,
    last_poses: HashMap<u16, Vec3>,
    /// The most any plate's body moved between two frames.
    step: f32,
}

impl PlateTracker {
    fn note(&mut self, poses: &[KinematicPose]) {
        for pose in poses
            .iter()
            .filter(|pose| self.joints.contains(&pose.joint))
        {
            if let Some(before) = self.last_poses.insert(pose.joint, pose.translation) {
                self.step = self.step.max(before.distance(pose.translation));
            }
        }
    }
}

struct Catwalk {
    cell: MovingCell,
    door: EntityId,
    plates: PlateTracker,
    ledge_top: f32,
}

impl Catwalk {
    fn in_vault_111_cryo() -> Self {
        let mut cell = interior_cell(VAULT_111_CRYO);
        let ledge_top = marker_top(&cell.colliders, LEDGE_MARKER);
        let door = refr_entity_id(GEAR_DOOR);
        let gear_door = take_animated(&mut cell, door);
        let joints = plate_joints(&gear_door.rig);
        Self {
            cell: MovingCell::new(cell, gear_door),
            door,
            plates: PlateTracker {
                joints,
                last_poses: HashMap::new(),
                step: 0.0,
            },
            ledge_top,
        }
    }

    fn outcome(&self, start: Vec3, ledge_top: f32) -> Outcome {
        let feet = self.cell.feet();
        let head = feet + Vec3::Z * EyeHeights::default().standing();
        let surface = self
            .cell
            .surface_below(head)
            .unwrap_or_else(|| panic!("no surface below the player at {feet}"));
        let tolerance = self.plates.step;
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
fn after_the_graph_takes_stage2_a_player_in_the_tip_path_ends_on_the_deck() {
    let mut catwalk = Catwalk::in_vault_111_cryo();
    let ledge_top = catwalk.ledge_top;
    assert!(
        catwalk.cell.waits_for_surface_below(Vec3::new(
            LEDGE_SPOT[0],
            LEDGE_SPOT[1],
            ORIGINAL_DECK_FEET_Z,
        )),
        "no collision below the ledge after {MAX_COLLIDER_TICKS} ticks"
    );

    let spot = Vec3::new(LEDGE_SPOT[0], LEDGE_SPOT[1], ledge_top);
    catwalk.cell.sim.apply(SimCommand::SpawnPlayer {
        pos: bethesda_space::position_to_engine(spot.x, spot.y, spot.z),
    });
    assert!(
        catwalk.cell.comes_to_rest(MAX_REST_TICKS),
        "the player did not come to rest on the ledge within {MAX_REST_TICKS} steps"
    );
    let start = catwalk.cell.feet();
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

    let frames_per_second = (1.0 / FIXED_DT).round() as u32;
    let mut rows = vec![Row {
        seconds: 0.0,
        feet: start,
        grounded: true,
    }];
    catwalk.plates.note(catwalk.cell.poses());
    let door = catwalk.door;
    let (seconds, frames) = catwalk.cell.runs_event_clip_to_end(
        door,
        EXTENSION_EVENT,
        EXTENDED_STATE,
        |cell, frames| {
            catwalk.plates.note(cell.poses());
            if frames % frames_per_second == 0 {
                rows.push(Row {
                    seconds: frames as f32 * FIXED_DT,
                    feet: cell.feet(),
                    grounded: cell.sim.player_debug().grounded,
                });
            }
        },
    );
    let at_rest = catwalk.cell.comes_to_rest(MAX_REST_TICKS);
    rows.push(Row {
        seconds: (frames + 1) as f32 * FIXED_DT,
        feet: catwalk.cell.feet(),
        grounded: catwalk.cell.sim.player_debug().grounded,
    });

    let outcome = catwalk.outcome(start, ledge_top);
    let end = catwalk.cell.feet();
    print_rows(&rows);
    println!(
        "{EXTENSION_EVENT}: the graph reported {:.2} s of clip left at the event, plates move at most {:.2} engine units (10 game units) per step; ledge top {ledge_top:.2}; \
         the player started at {start}, ended at {end}, at rest: {at_rest}; outcome {outcome:?}; \
         the original lifted the player to z {ORIGINAL_DECK_FEET_Z}, y unchanged",
        seconds, catwalk.plates.step
    );

    assert_eq!(
        outcome,
        Outcome::LiftedOntoDeck,
        "the player ended at {end}, the original's ended at z {ORIGINAL_DECK_FEET_Z}"
    );
    assert!(
        (end.y - start.y).abs() <= catwalk.plates.step,
        "the catwalk moves along x only, the player's y went from {} to {}",
        start.y,
        end.y
    );
}
