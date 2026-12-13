//! Installed ragdolls keep their authored poses through activation. Ignored: needs a converted
//! installation (`OPENFO4_INSTALL_DIR`).

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use rapier3d::prelude::RigidBodyHandle;

use super::PhysicsContext;
use crate::rendering::world_streamer::real_install::interior_collision;
use crate::sim::CellGrid;

/// Interiors with the most authored ragdoll poses (XRGD) in the installed database:
/// `FallonsDepartmentStore01`, `Vault75`, `TheBigDig01`, `MiltonGeneral01`.
const CELLS: [&str; 4] = [
    "03D7DC:Fallout4.esm",
    "0C01A7:Fallout4.esm",
    "04E428:Fallout4.esm",
    "03430D:Fallout4.esm",
];
const GRID: CellGrid = (0, 0);
/// Each reconcile spawns a bounded number of ragdolls; this many cover the live-ragdoll cap.
const RECONCILE_ROUNDS: usize = 16;
/// Twenty seconds at the fixed tick, as long as the measurement the baseline comes from.
const TICKS: usize = 1200;
/// 1 cm at 7 u/m: a bone that moved this far has visibly left its authored pose.
const VISIBLE_UNITS: f32 = 0.07;

/// How the cells are activated before the remaining ticks run.
#[derive(Clone, Copy)]
enum Activation {
    /// Every reconcile round, then the ticks: the step benchmark's order, with no fold.
    AllRoundsThenStep,
    /// Per tick the physics centre, a fold, then the step, as streaming does.
    GameOrder,
}

/// Ragdoll bone handles: the dynamic bodies that are not tracked clutter.
fn bone_handles(context: &PhysicsContext) -> Vec<RigidBodyHandle> {
    let clutter: HashSet<RigidBodyHandle> =
        context.dyn_bodies.values().map(|db| db.handle).collect();
    context
        .world
        .bodies
        .iter()
        .filter(|(handle, body)| body.is_dynamic() && !clutter.contains(handle))
        .map(|(handle, _)| handle)
        .collect()
}

fn record_new_bones(context: &PhysicsContext, spawned: &mut HashMap<RigidBodyHandle, Vec3>) {
    for handle in bone_handles(context) {
        spawned
            .entry(handle)
            .or_insert_with(|| context.world.bodies[handle].translation());
    }
}

/// Activates `cell`, runs `TICKS` ticks and returns how many bones spawned and how many of them
/// ended more than `VISIBLE_UNITS` from where they spawned.
fn bones_moved(cell: &str, activation: Activation) -> (usize, usize) {
    let (batch, baked) = interior_collision(cell);
    let mut context = PhysicsContext::new();
    context.set_interior_mode(true);
    context.add_cell(GRID, &batch, Some(&baked));
    let mut spawned = HashMap::new();
    for tick in 0..TICKS {
        match activation {
            Activation::AllRoundsThenStep if tick == 0 => {
                for _ in 0..RECONCILE_ROUNDS {
                    context.set_physics_center(GRID, 1);
                }
                record_new_bones(&context, &mut spawned);
            }
            Activation::GameOrder if tick < RECONCILE_ROUNDS => {
                context.set_physics_center(GRID, 1);
                record_new_bones(&context, &mut spawned);
                context.fold();
            }
            Activation::AllRoundsThenStep | Activation::GameOrder => {}
        }
        context.step();
    }
    let moved = spawned
        .iter()
        .filter(|(handle, start)| {
            context
                .world
                .bodies
                .get(**handle)
                .is_some_and(|body| body.translation().distance(**start) > VISIBLE_UNITS)
        })
        .count();
    (spawned.len(), moved)
}

/// Bones moved visibly over all `CELLS`, asserting that ragdolls spawned at all.
fn total_bones_moved(activation: Activation) -> usize {
    let (mut bones, mut moved) = (0, 0);
    for cell in CELLS {
        let (cell_bones, cell_moved) = bones_moved(cell, activation);
        println!("{cell}: {cell_moved} of {cell_bones} bones moved more than {VISIBLE_UNITS} u");
        bones += cell_bones;
        moved += cell_moved;
    }
    println!("total: {moved} of {bones} bones moved more than {VISIBLE_UNITS} u");
    assert!(bones > 0, "no ragdoll spawned in {CELLS:?}");
    moved
}

/// Without the pass restoring resting bodies' sleep state, the step benchmark's activation moves
/// about 1928 of 2114 bones over these cells; with it, 253 to 254 over repeated runs. The bound
/// is 320, a quarter above that for small solver changes and far below the broken count. An
/// earlier figure of 597 came from a different body set (2161 bones, an exterior block included).
const BENCHMARK_ORDER_BOUND: usize = 320;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
fn installed_ragdolls_activated_in_the_benchmark_order_keep_their_authored_poses() {
    let moved = total_bones_moved(Activation::AllRoundsThenStep);

    assert!(moved < BENCHMARK_ORDER_BOUND, "{moved} bones moved");
}

/// Without the pass restoring resting bodies' sleep state, the game's order moves about 1923 of
/// 2114 bones; with it, 582 to 584 over repeated runs. Ragdolls spawned on a later tick can
/// still join an island whose clutter is settling, which stays awake past their three-step fold.
/// The count is not exact between runs because the clutter bodies are activated in hash-map
/// order, which changes the solver's body order; ragdolls spawn in entity order, which pins the
/// rest (spawning in the map's order spread it from 579 to 674). The bound is 680: above that
/// whole spread, and far below the broken count.
const GAME_ORDER_BOUND: usize = 680;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
fn installed_ragdolls_activated_in_game_order_keep_their_authored_poses() {
    let moved = total_bones_moved(Activation::GameOrder);

    assert!(moved < GAME_ORDER_BOUND, "{moved} bones moved");
}
