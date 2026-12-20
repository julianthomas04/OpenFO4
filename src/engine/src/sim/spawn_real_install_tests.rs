//! The dev spawn (`OPENFO4_SPAWN`) on a converted installation's Commonwealth collision, against
//! positions measured in the original game. Ignored by default (needs an installation).
//!
//! Precondition: the installation's collision sidecars come from the current collision extractor
//! (`installer collision-only` after an extractor change). A physics bake is not needed: a cell's
//! collider blobs are keyed by their sidecar's content, so a missing blob is built from the
//! sidecar and stored in the installation's `cache/physics`.

use glam::Vec3;

use super::commands::SimCommand;
use super::player::soles_below;
use super::test_world::tick;
use super::{EyeHeights, PlayerMovement, SimWorld, WorldClock, world_to_grid};
use crate::bethesda_space;
use crate::rendering::world_streamer::real_install::commonwealth_collision;

/// The capture suite's standard spot near Sanctuary: x and y of its `player.setpos`, and the feet
/// height the original game's `GetPos Z` reads there after the player landed.
const SUITE_SPOT: [f32; 2] = [-82352.0, 87600.0];
const SUITE_SPOT_FEET_Z: f32 = 7694.14;
/// The z of the suite's `OPENFO4_SPAWN`, 6 units above the original game's feet: the spawn's
/// downward ray starts there.
const SUITE_SPAWN_Z: f32 = 7700.14;
/// Upper bound of fixed steps for a placement to settle: the controller's depenetration moves a
/// capsule at most a quarter of its height per step.
const MAX_SETTLE_TICKS: u32 = 10;
/// Bethesda units: twice the half-unit gap the character controller keeps between the capsule and
/// the ground (`player::OFFSET`), within which the soles come to rest.
const TOLERANCE: f32 = 1.0;
/// Bethesda units: horizontal and vertical travel per step at or below this is contact jitter, the
/// controller's own skin gap (`player::OFFSET`).
const REST_JITTER: f32 = 0.05;

/// A sim holding the collision of the cell at `at` and its eight neighbours, the cells whose
/// colliders a capsule at `at` can touch. The cell at `at` must have collision; a neighbour may
/// have none (no collider in it).
pub(super) fn commonwealth_around(at: Vec3) -> SimWorld {
    let (cx, cy) = world_to_grid(at);
    let grids: Vec<_> = (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy)))
        .collect();
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    for (grid, collision) in grids.iter().zip(commonwealth_collision(&grids)) {
        match collision {
            Some((batch, baked)) => sim.apply(SimCommand::AddCellColliders {
                grid: *grid,
                batch,
                baked: Some(baked),
            }),
            None => assert_ne!(
                *grid,
                (cx, cy),
                "the cell {grid:?} under the spawn has no collision in the installation"
            ),
        }
    }
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: (cx, cy),
        radius: 1,
    });
    sim
}

/// Ticks until the player stands on the ground and moves no further than contact jitter
/// (`REST_JITTER`) between two steps; panics when that takes more than `MAX_SETTLE_TICKS`.
pub(super) fn settle(sim: &mut SimWorld) {
    settle_within(sim, MAX_SETTLE_TICKS);
}

/// [`settle`] with a bound of `max_ticks` fixed steps, for a placement that falls further.
pub(super) fn settle_within(sim: &mut SimWorld, max_ticks: u32) {
    let mut previous = sim.player_debug().pos;
    for _ in 0..max_ticks {
        tick(sim, 1);
        let player = sim.player_debug();
        if player.grounded && player.pos.distance(previous) <= REST_JITTER {
            return;
        }
        previous = player.pos;
    }
    panic!("the player did not come to rest on the ground within {max_ticks} steps");
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_suite_spawn_stands_the_feet_where_the_original_game_does() {
    let [x, y] = SUITE_SPOT;
    let requested = bethesda_space::position_to_engine(x, y, SUITE_SPAWN_Z);
    let mut sim = commonwealth_around(requested);

    sim.apply(SimCommand::SpawnPlayer { pos: requested });
    settle(&mut sim);

    let feet = bethesda_space::position_from_engine(soles_below(sim.player_debug().pos));
    let expected = Vec3::new(x, y, SUITE_SPOT_FEET_Z);
    assert!(
        (feet - expected).abs().max_element() <= TOLERANCE,
        "feet at {feet}, the original game's at {expected}"
    );
}
