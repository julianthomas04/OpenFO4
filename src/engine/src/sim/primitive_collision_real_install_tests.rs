//! The player stands on the boxes of placed collision markers, on a converted installation's
//! `Vault111Cryo` and Commonwealth collision. Ignored by default (needs an installation).
//!
//! The rest height is the box top: the controller keeps its own gap (`player::OFFSET`) between the
//! capsule and the ground and the soles come to rest within it, so that gap is the whole tolerance.

use glam::{Mat3, Vec3};

use super::commands::SimCommand;
use super::mirror::scene_query_filter;
use super::player::{OFFSET, PLAYER_SHAPE, soles_below};
use super::spawn_real_install_tests::{commonwealth_around, settle, settle_within};
use super::test_world::tick;
use super::{EyeHeights, PlayerMovement, SimWorld, WorldClock};
use crate::bethesda_space::{self, UNITS_TO_ENGINE};
use crate::rendering::world_streamer::real_install::interior_collision;
use crate::sim::collision::{CellColliderBatch, PrimitiveCollider};
use rapier3d::prelude::{Capsule, Pose};
const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
/// The collision marker box the cryo ledge is made of.
pub(crate) const LEDGE_MARKER: &str = "23223D:Fallout4.esm";
/// Bethesda units above the box top the spawn's downward ray starts, as in the suite spawn.
const SPAWN_ABOVE_TOP: f32 = 6.0;
/// Fixed steps the interior's colliders may take to be inserted, and the player to fall onto the box.
const MAX_COLLIDER_TICKS: u32 = 600;
const MAX_FALL_TICKS: u32 = 120;
/// The margin steps, in Bethesda units, a spot is cleared by, and the most of them tried.
const CLEARANCE_STEP: f32 = 0.5;
const MAX_CLEARANCE_STEPS: u32 = 12;
/// The least a spot must clear: twice the controller gap.
const MIN_CLEARANCE: f32 = 1.0;
/// Grid of the spots tried on the box top, and the height steps along the fall that are probed.
const SPOT_STEP: f32 = 1.0;
const FALL_SAMPLE_STEP: f32 = 2.0;
/// How far the grown capsule starts above the box top.
const FLOOR_GAP: f32 = 0.1;
/// The feet heights the original game measured on the ledge (two captures).
pub(crate) const ORIGINAL_LEDGE_FEET_Z: [f32; 2] = [6.04, 6.21];

/// The spawn destination of the vault's exterior load door (`01F180`): on the marker `04BAEE`.
const VAULT_DOOR_ARRIVAL: [f32; 3] = [-88_744.7, 90_515.26, 8967.667];
/// The feet height the original game measured at that arrival (captures C0 and C1).
const ORIGINAL_ARRIVAL_FEET_Z: f32 = 8967.05;

/// The controller gap in Bethesda units: the soles rest within it of the surface.
pub(crate) fn controller_gap() -> f32 {
    OFFSET / UNITS_TO_ENGINE
}

fn feet_z(sim: &SimWorld) -> f32 {
    bethesda_space::position_from_engine(soles_below(sim.player_debug().pos)).z
}

/// The top of the marker `key`'s box in Bethesda units, from its collider.
pub(crate) fn marker_top(batch: &CellColliderBatch, key: &str) -> f32 {
    let marker = batch
        .primitives
        .iter()
        .find(|marker| marker.ref_key == key)
        .unwrap_or_else(|| panic!("{key} has no box collider in the cell"));
    let up_in_the_box = marker.rotation.inverse() * Vec3::Y;
    let reach = up_in_the_box.abs().dot(marker.half_extents);
    bethesda_space::position_from_engine(Vec3::new(0.0, marker.translation.y + reach, 0.0)).z
}

/// Ticks until the cell's colliders are all inserted, which the sim queues and inserts within its
/// ticks; panics when they are not within `MAX_COLLIDER_TICKS`.
fn wait_for_collision(sim: &mut SimWorld) {
    for _ in 0..MAX_COLLIDER_TICKS {
        if !sim.has_pending_colliders() {
            return;
        }
        tick(sim, 1);
    }
    panic!("colliders still pending after {MAX_COLLIDER_TICKS} steps");
}

/// The widest margin in Bethesda units that the player capsule, grown by it, keeps from every
/// collider but the marker's box over the fall from `SPAWN_ABOVE_TOP` to the box top at `spot`;
/// 0 when it does not even clear the first step.
fn clearance_at(sim: &SimWorld, spot: [f32; 2], top: f32) -> f32 {
    let queries = sim
        .physics
        .world
        .query_pipeline_with_filter(scene_query_filter());
    let [segment_bottom, segment_top] = PLAYER_SHAPE.segment();
    let centre_above_soles = PLAYER_SHAPE.radius() + segment_top.y;
    let [x, y] = spot;
    let on_the_box = bethesda_space::position_to_engine(x, y, top);
    let mut cleared = 0.0;
    for step in 1..=MAX_CLEARANCE_STEPS {
        let margin = step as f32 * CLEARANCE_STEP;
        let grown = Capsule::new(
            segment_bottom,
            segment_top,
            PLAYER_SHAPE.radius() + margin * UNITS_TO_ENGINE,
        );
        let lowest = on_the_box.y + (FLOOR_GAP + margin) * UNITS_TO_ENGINE + centre_above_soles;
        let mut lift = 0.0;
        while lift <= SPAWN_ABOVE_TOP {
            let centre = Vec3::new(on_the_box.x, lowest + lift * UNITS_TO_ENGINE, on_the_box.z);
            if queries
                .intersect_shape(Pose::from_translation(centre), &grown)
                .next()
                .is_some()
            {
                return cleared;
            }
            lift += FALL_SAMPLE_STEP;
        }
        cleared = margin;
    }
    cleared
}

/// The point on the top of `marker`'s box, in a grid of `SPOT_STEP`, where the player capsule
/// keeps the widest margin from the rest of the cell, and that margin. The box is turned about
/// the vertical only.
fn roomiest_spot_on(sim: &SimWorld, marker: &PrimitiveCollider, top: f32) -> ([f32; 2], f32) {
    let axes = Mat3::from_quat(marker.rotation);
    let reach = axes.x_axis.abs() * marker.half_extents.x
        + axes.y_axis.abs() * marker.half_extents.y
        + axes.z_axis.abs() * marker.half_extents.z;
    let centre = bethesda_space::position_from_engine(marker.translation);
    let to_local = marker.rotation.inverse();
    let mut best = ([centre.x, centre.y], 0.0);
    let mut x = centre.x - reach.x / UNITS_TO_ENGINE;
    while x <= centre.x + reach.x / UNITS_TO_ENGINE {
        let mut y = centre.y - reach.z / UNITS_TO_ENGINE;
        while y <= centre.y + reach.z / UNITS_TO_ENGINE {
            let offset =
                to_local * (bethesda_space::position_to_engine(x, y, 0.0) - marker.translation);
            let inside =
                offset.x.abs() <= marker.half_extents.x && offset.z.abs() <= marker.half_extents.z;
            if inside {
                let clearance = clearance_at(sim, [x, y], top);
                if clearance > best.1 {
                    best = ([x, y], clearance);
                }
            }
            y += SPOT_STEP;
        }
        x += SPOT_STEP;
    }
    best
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_player_above_the_cryo_ledge_rests_on_its_marker_box() {
    let (batch, baked) = interior_collision(VAULT_111_CRYO);
    let top = marker_top(&batch, LEDGE_MARKER);
    let marker = batch
        .primitives
        .iter()
        .find(|marker| marker.ref_key == LEDGE_MARKER)
        .unwrap_or_else(|| panic!("{LEDGE_MARKER} has no box collider in the cell"))
        .clone();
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
    wait_for_collision(&mut sim);
    // Insertion alone does not update the query BVH; the physics step does.
    tick(&mut sim, 1);

    let ([x, y], clearance) = roomiest_spot_on(&sim, &marker, top);
    assert!(
        clearance >= MIN_CLEARANCE,
        "no spot on the box keeps {MIN_CLEARANCE} from the cell, the best is {clearance} at ({x}, {y})"
    );
    sim.apply(SimCommand::SpawnPlayer {
        pos: bethesda_space::position_to_engine(x, y, top + SPAWN_ABOVE_TOP),
    });
    settle_within(&mut sim, MAX_FALL_TICKS);

    let feet = feet_z(&sim);
    println!(
        "cryo ledge at ({x:.1}, {y:.1}), {clearance} clear: box top {top:.2}, feet {feet:.2}; against the original's {:.2} and {:.2} at another spot: {:+.2} and {:+.2}",
        ORIGINAL_LEDGE_FEET_Z[0],
        ORIGINAL_LEDGE_FEET_Z[1],
        feet - ORIGINAL_LEDGE_FEET_Z[0],
        feet - ORIGINAL_LEDGE_FEET_Z[1],
    );
    assert!(
        (feet - top).abs() <= controller_gap(),
        "feet at {feet}, the box top is {top}, the controller gap {}",
        controller_gap()
    );
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_player_arriving_from_the_vault_door_rests_on_the_marker_04baee() {
    let [x, y, z] = VAULT_DOOR_ARRIVAL;
    let requested = bethesda_space::position_to_engine(x, y, z);
    let mut sim = commonwealth_around(requested);

    sim.apply(SimCommand::SpawnPlayer { pos: requested });
    settle(&mut sim);

    let feet = feet_z(&sim);
    println!(
        "vault door arrival: feet {feet:.2}, the original's {ORIGINAL_ARRIVAL_FEET_Z:.2}: {:+.2}",
        feet - ORIGINAL_ARRIVAL_FEET_Z
    );
    assert!(sim.player_debug().grounded);
    assert!(
        (feet - ORIGINAL_ARRIVAL_FEET_Z).abs() <= controller_gap(),
        "feet at {feet}, the original game's {ORIGINAL_ARRIVAL_FEET_Z}, the controller gap {}",
        controller_gap()
    );
}
