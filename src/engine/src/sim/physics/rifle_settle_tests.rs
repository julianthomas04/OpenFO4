//! A placed Hunting Rifle in an installed interior settles and sleeps. Ignored: needs a converted
//! installation (`OPENFO4_INSTALL_DIR`).

use super::PhysicsContext;
use crate::rendering::world_streamer::real_install::interior_collision;
use crate::sim::{CellGrid, refr_entity_id};

const SANDY_COVES_HOME: &str = "0252BF:Fallout4.esm";
const PLACED_RIFLE: &str = "14BFE5:Fallout4.esm";
const GRID: CellGrid = (0, 0);
const RECONCILE_ROUNDS: usize = 16;
const SECONDS: usize = 20;
const TICKS_PER_SECOND: usize = 60;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
fn the_placed_hunting_rifle_of_sandy_coves_settles_and_sleeps() {
    let (batch, baked) = interior_collision(SANDY_COVES_HOME);
    let mut context = PhysicsContext::new();
    context.set_interior_mode(true);
    context.add_cell(GRID, &batch, Some(&baked));
    for _ in 0..RECONCILE_ROUNDS {
        context.set_physics_center(GRID, 1);
        context.fold();
    }
    let handle = context
        .dyn_bodies
        .get(&refr_entity_id(PLACED_RIFLE))
        .expect("the placed rifle is a dynamic body")
        .handle;

    for second in 0..SECONDS {
        for _ in 0..TICKS_PER_SECOND {
            context.step();
        }
        let body = &context.world.bodies[handle];
        println!(
            "t={second}s pos {} linvel {} angvel {} sleeping {} awake bodies {}",
            body.translation(),
            body.linvel(),
            body.angvel(),
            body.is_sleeping(),
            context
                .world
                .bodies
                .iter()
                .filter(|(_, body)| body.is_dynamic() && !body.is_sleeping())
                .count()
        );
    }
    let body = &context.world.bodies[handle];
    for collider in body.colliders() {
        let aabb = context.world.colliders[*collider].compute_aabb();
        println!("collider {:?} .. {:?}", aabb.mins, aabb.maxs);
    }
    assert!(context.world.bodies[handle].is_sleeping());
}
