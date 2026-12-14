//! The dev spawn (`OPENFO4_SPAWN`) on a converted installation's Commonwealth collision, against
//! positions measured in the original game. Ignored by default (needs an installation).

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
/// The suite's `OPENFO4_SPAWN` z: the downward spawn ray starts this far above the ground.
const SUITE_SPAWN_Z: f32 = 7700.14;
/// Enough fixed steps for a placement to settle: the controller's depenetration moves a capsule
/// at most a quarter of its height per step.
const SETTLE_TICKS: u32 = 10;
/// Bethesda units.
const TOLERANCE: f32 = 1.0;

/// A sim holding the collision of the cell at `at` and its eight neighbours, the cells whose
/// colliders a capsule at `at` can touch.
fn commonwealth_around(at: Vec3) -> SimWorld {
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
        if let Some((batch, baked)) = collision {
            sim.apply(SimCommand::AddCellColliders {
                grid: *grid,
                batch,
                baked: Some(baked),
            });
        }
    }
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: (cx, cy),
        radius: 1,
    });
    sim
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_suite_spawn_stands_the_feet_where_the_original_game_does() {
    let [x, y] = SUITE_SPOT;
    let requested = bethesda_space::position_to_engine(x, y, SUITE_SPAWN_Z);
    let mut sim = commonwealth_around(requested);

    sim.apply(SimCommand::SpawnPlayer { pos: requested });
    tick(&mut sim, SETTLE_TICKS);

    let feet = bethesda_space::position_from_engine(soles_below(sim.player_debug().pos));
    let expected = Vec3::new(x, y, SUITE_SPOT_FEET_Z);
    assert!(
        (feet - expected).abs().max_element() <= TOLERANCE,
        "feet at {feet}, the original game's at {expected}"
    );
}
