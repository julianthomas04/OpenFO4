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

const WALK_START_DISTANCE: f32 = 80.0;
const WALK_SECONDS: u32 = 4;
const COMPARISON_PROPS: usize = 8;
const COMPARISON_PROP: &str = "14BFA2:Fallout4.esm";
const COMPARISON_RADIUS: f32 = 60.0;

/// Placements of dynamic, mass-bearing props near `rifle`, nearest first, that are no weapon part.
fn nearby_props(
    batch: &crate::sim::collision::CellColliderBatch,
    rifle: Vec3,
) -> Vec<(String, Vec3)> {
    let mut props: Vec<(String, Vec3)> = batch
        .objects
        .iter()
        .filter(|group| group.dynamic && group.ragdoll_sidecar.is_none())
        .flat_map(|group| &group.placements)
        .filter(|placement| placement.part_local.is_none())
        .filter_map(|placement| Some((placement.ref_key.clone()?, placement.translation)))
        .filter(|(_, at)| at.distance(rifle) < COMPARISON_RADIUS && at.distance(rifle) > 0.5)
        .collect();
    props.sort_by(|a, b| a.1.distance(rifle).total_cmp(&b.1.distance(rifle)));
    props.dedup_by(|a, b| a.0 == b.0);
    props.truncate(COMPARISON_PROPS);
    props
}

/// Walks the player from `WALK_START_DISTANCE` Bethesda units west of `target` straight at it and
/// returns how far the body of `ref_key` ended from where it was placed.
fn walk_into(ref_key: &str, target: Vec3, approach: Vec3) -> (f32, f32) {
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
    let target_beth = bethesda_space::position_from_engine(target);
    let spawn_beth = target_beth - approach * WALK_START_DISTANCE + Vec3::Z * 2.0;
    let spawn = bethesda_space::position_to_engine(spawn_beth.x, spawn_beth.y, spawn_beth.z);
    sim.apply(SimCommand::SpawnPlayer { pos: spawn });
    tick(&mut sim, TICKS_PER_SECOND);
    let towards = target - sim.player_debug().pos;
    super::test_world::hold(
        &mut sim,
        super::test_world::running(towards.z.atan2(towards.x)),
    );

    let entity = refr_entity_id(ref_key);
    let mut poses: Vec<DynamicPose> = Vec::new();
    let mut at = target;
    for _ in 0..WALK_SECONDS * TICKS_PER_SECOND {
        tick(&mut sim, 1);
        sim.dynamic_poses(&mut poses);
        if let Some(pose) = poses.iter().find(|pose| pose.entity == entity) {
            at = pose.translation;
        }
    }
    let gap = sim.player_debug().pos - target;
    let reach = gap.x.hypot(gap.z);
    (at.distance(target), reach)
}

/// Per approach (west, east, south, north) the displacement of `ref_key`'s body and whether the
/// walker got to within `REACHED` engine units of it.
fn walk_from_every_side(ref_key: &str, target: Vec3) -> Vec<(Vec3, f32, bool)> {
    [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y]
        .into_iter()
        .map(|approach| {
            let (displaced, reach) = walk_into(ref_key, target, approach);
            (approach, displaced, reach < REACHED)
        })
        .collect()
}
const REACHED: f32 = 4.0;

/// Print-only: the same four fixed approaches into the placed rifle and an ordinary loose prop.
/// Whether the world poses the rifle's sights (`model_repose`) is a build-time choice, so the two
/// runs this compares are two builds of the same test; no single run can assert a bound.
#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn walking_into_the_placed_rifle_and_a_loose_prop_from_four_sides() {
    let (batch, _) = interior_collision(SANDY_COVES_HOME);
    let rifle = bethesda_space::position_to_engine(RIFLE_AT[0], RIFLE_AT[1], RIFLE_AT[2]);
    let prop = nearby_props(&batch, rifle)
        .into_iter()
        .find(|(ref_key, _)| ref_key == COMPARISON_PROP)
        .expect("the comparison prop is placed beside the rifle");
    for (label, ref_key, at) in [
        ("rifle", PLACED_RIFLE, rifle),
        ("prop", COMPARISON_PROP, prop.1),
    ] {
        for (approach, displaced, reached) in walk_from_every_side(ref_key, at) {
            println!(
                "{label} {ref_key} from {approach}: displaced {displaced:.2} reached {reached}"
            );
        }
    }
}
