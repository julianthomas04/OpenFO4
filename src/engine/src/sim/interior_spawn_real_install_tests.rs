//! Spawning beside the placed Hunting Rifle of `SandyCovesHome01` does not shove it away. Ignored
//! by default (needs an installation).
//!
//! A spawn whose capsule (radius `player::RADIUS`) overlaps a collider of the rifle depenetrates
//! against it and flings the rifle: the suite's former view A spawn `5470.8, 1069.8, 7046.0` is
//! 16 units from the rifle's front sight collider, 9 units inside the capsule's reach, and sent the
//! rifle 120 units away.

use glam::Vec3;

use super::commands::SimCommand;
use super::test_world::tick;
use super::{DynamicPose, EyeHeights, PlayerMovement, SimWorld, WorldClock, refr_entity_id};
use crate::bethesda_space;
use crate::rendering::world_streamer::real_install::interior_collision;

const SANDY_COVES_HOME: &str = "0252BF:Fallout4.esm";
const PLACED_RIFLE: &str = "14BFE5:Fallout4.esm";
/// The placed rifle's position, in Bethesda units.
const RIFLE_AT: [f32; 3] = [5494.807, 1102.7833, 7050.7686];
/// Spawns of the suite's rifle views, in Bethesda units: west of the rifle (view A, 34 units from
/// the front sight collider), the earlier view A, and south of it (view B).
const SPAWNS: [[f32; 3]; 3] = [
    [5455.0, 1065.7, 7046.0],
    [5434.9, 1105.6, 7044.0],
    [5507.6, 1032.8, 7044.0],
];
/// Engine units the rifle may settle from where it is placed.
const SETTLE: f32 = 1.5;
const SECONDS: u32 = 5;
const TICKS_PER_SECOND: u32 = 60;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_spawn_beside_the_placed_rifle_does_not_move_it() {
    for spawn in SPAWNS {
        assert_rifle_stays(spawn);
    }
}

fn assert_rifle_stays(spawn: [f32; 3]) {
    let (batch, baked) = interior_collision(SANDY_COVES_HOME);
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    sim.apply(SimCommand::SetInteriorMode(true));
    sim.apply(SimCommand::AddCellColliders {
        grid: (0, 0),
        batch,
        baked: Some(baked),
    });
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: (0, 0),
        radius: 1,
    });
    sim.apply(SimCommand::SpawnPlayer {
        pos: bethesda_space::position_to_engine(spawn[0], spawn[1], spawn[2]),
    });

    let placed = bethesda_space::position_to_engine(RIFLE_AT[0], RIFLE_AT[1], RIFLE_AT[2]);
    let rifle = refr_entity_id(PLACED_RIFLE);
    let mut poses: Vec<DynamicPose> = Vec::new();
    for _ in 0..SECONDS * TICKS_PER_SECOND / 10 {
        tick(&mut sim, TICKS_PER_SECOND / 10);
        sim.dynamic_poses(&mut poses);
        if let Some(pose) = poses.iter().find(|pose| pose.entity == rifle) {
            let moved: f32 = Vec3::distance(pose.translation, placed);
            assert!(
                moved < SETTLE,
                "spawn {spawn:?}: the rifle is {moved} units from where it is placed"
            );
        }
    }
}
