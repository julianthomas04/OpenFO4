//! The player stands on the boxes of placed collision markers, on a converted installation's
//! `Vault111Cryo` and Commonwealth collision. Ignored by default (needs an installation).
//!
//! The rest height is the box top: the controller keeps its own gap (`player::OFFSET`) between the
//! capsule and the ground and the soles come to rest within it, so that gap is the whole tolerance.

use glam::Vec3;

use super::commands::SimCommand;
use super::player::{OFFSET, soles_below};
use super::spawn_real_install_tests::{commonwealth_around, settle, settle_within};
use super::test_world::tick;
use super::{EyeHeights, PlayerMovement, SimWorld, WorldClock};
use crate::bethesda_space::{self, UNITS_TO_ENGINE};
use crate::rendering::world_streamer::real_install::interior_collision;
use crate::sim::collision::CellColliderBatch;

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
/// The collision marker box the cryo ledge is made of.
pub(crate) const LEDGE_MARKER: &str = "23223D:Fallout4.esm";
/// Where the original game's capture put the player on the ledge: x and y of the spawn, which is
/// inside the marker's footprint.
const LEDGE_SPOT: [f32; 2] = [-4440.71, -282.0];
/// Bethesda units above the box top the spawn's downward ray starts, as in the suite spawn.
const SPAWN_ABOVE_TOP: f32 = 6.0;
/// Fixed steps the interior's colliders may take to be inserted, and the player to fall onto the box.
const MAX_COLLIDER_TICKS: u32 = 600;
const MAX_FALL_TICKS: u32 = 120;
/// A ray this long reaches every surface of the cell from any height inside it.
const PROBE_REACH: f32 = 10_000.0;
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

/// Ticks until the collision inserts below `above`, which the sim queues and inserts within its
/// ticks; panics when it does not within `MAX_COLLIDER_TICKS`.
fn wait_for_collision_below(sim: &mut SimWorld, above: Vec3) {
    for _ in 0..MAX_COLLIDER_TICKS {
        if sim
            .static_ray_distance(above, Vec3::NEG_Y, PROBE_REACH)
            .is_some()
        {
            return;
        }
        tick(sim, 1);
    }
    panic!("no collision below {above} after {MAX_COLLIDER_TICKS} steps");
}
#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_player_above_the_cryo_ledge_rests_on_its_marker_box() {
    let (batch, baked) = interior_collision(VAULT_111_CRYO);
    let top = marker_top(&batch, LEDGE_MARKER);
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
    let [x, y] = LEDGE_SPOT;
    let above_the_box = bethesda_space::position_to_engine(x, y, top + SPAWN_ABOVE_TOP);
    wait_for_collision_below(&mut sim, above_the_box);
    sim.apply(SimCommand::SpawnPlayer { pos: above_the_box });

    settle_within(&mut sim, MAX_FALL_TICKS);

    let feet = feet_z(&sim);
    println!(
        "cryo ledge: box top {top:.2}, feet {feet:.2}; against the original's {:.2} and {:.2}: {:+.2} and {:+.2}",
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
