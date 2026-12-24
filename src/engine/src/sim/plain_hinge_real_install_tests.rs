//! The plain hinge models of an installation (gates, a mirror ball, a fan light) become the bodies
//! and joints of their sidecars in the sim, and a player running at the default pace gets through the
//! gear room gate. Ignored by default: they need the conversion with extractor version 5.
//!
//! The models, the base objects placing them and the cells holding those are found at run time;
//! only the route walk names a cell, a spawn and the durations of its scenario.

use std::sync::Arc;

use glam::Vec3;

use rapier3d::parry::query::details::ShapeCastOptions;
use rapier3d::prelude::{Capsule, ImpulseJointHandle, Pose};

use super::collision::{CellColliderBatch, ObjectColliderGroup};
use super::commands::{PlayerInput, SimCommand};
use super::mirror::static_scene_query_filter;
use super::player::{OFFSET, PLAYER_SHAPE};
use super::test_world::{hold, position, running, tick};
use super::{CELL_SIZE_WORLD, EyeHeights, FIXED_DT, PlayerMovement, SimWorld, WorldClock};
use crate::bethesda_space;
use crate::rendering::world_streamer::real_install::{
    PlainHingeModel, interior_cells_placing, interior_collision, plain_hinge_models,
};
use crate::sim::bake::BakedCellColliders;

/// A listed model and an interior cell that holds a placement of it.
struct Placed<'a> {
    model: &'a PlainHingeModel,
    cell: String,
}

/// The first interior cell holding each of `models`; a model no interior places is printed.
fn placed_in_an_interior(models: &[PlainHingeModel]) -> Vec<Placed<'_>> {
    let mut pending: Vec<&PlainHingeModel> = models.iter().collect();
    let mut placed = Vec::new();
    for cell in interior_cells_placing(models) {
        if pending.is_empty() {
            break;
        }
        let (batch, _) = interior_collision(&cell);
        for group in &batch.objects {
            let holds_ragdoll = group.ragdoll_sidecar.is_some() && !group.placements.is_empty();
            if let Some(at) = pending.iter().position(|model| model.path == group.path)
                && holds_ragdoll
            {
                placed.push(Placed {
                    model: pending.remove(at),
                    cell: cell.clone(),
                });
            }
        }
    }
    for model in pending {
        println!("{}: no interior places it", model.path);
    }
    placed
}

/// The first placement of the model alone, with the shapes baked for its cell. Each call builds
/// the cell again, because a group cannot be copied.
fn group_of(placed: &Placed) -> (ObjectColliderGroup, BakedCellColliders) {
    let (batch, baked) = interior_collision(&placed.cell);
    let batch = Arc::try_unwrap(batch)
        .unwrap_or_else(|_| panic!("the collision batch of {} is shared", placed.cell));
    let mut group = batch
        .objects
        .into_iter()
        .find(|group| group.path == placed.model.path)
        .unwrap_or_else(|| panic!("{} left {}", placed.model.path, placed.cell));
    group.placements.truncate(1);
    (group, baked)
}
fn sim_holding(group: ObjectColliderGroup, baked: BakedCellColliders) -> SimWorld {
    let mut batch = CellColliderBatch::default();
    batch.objects.push(group);
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    sim.apply(SimCommand::SetInteriorMode(true));
    sim.apply(SimCommand::AddCellColliders {
        grid: (0, 0),
        batch: Arc::new(batch),
        baked: Some(baked),
    });
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: (0, 0),
        radius: 1,
    });
    tick(&mut sim, 2);
    sim
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn every_placed_plain_hinge_model_builds_the_bodies_and_hinges_of_its_sidecar() {
    let models = plain_hinge_models();
    assert!(!models.is_empty(), "no converted model holds plain hinges");
    let placed = placed_in_an_interior(&models);
    assert!(
        !placed.is_empty(),
        "none of the {} listed plain hinge models is placed in an interior",
        models.len()
    );
    for placed in &placed {
        let model = placed.model;
        let (group, baked) = group_of(placed);
        let sim = sim_holding(group, baked);
        let world = &sim.physics.world;
        assert_eq!(world.bodies.len(), model.bodies, "{}: bodies", model.path);
        assert_eq!(
            world.impulse_joints.len(),
            model.hinges,
            "{}: hinges",
            model.path
        );
        println!(
            "{}: {} bodies, {} hinges",
            model.path, model.bodies, model.hinges
        );
    }
}

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const ROUTE_SPAWN_X_GAME: f32 = -3200.0;
const ROUTE_SPAWN_Z_GAME: f32 = 0.0;
const ROUTE_LINES_Y_GAME: [f32; 3] = [-260.0, -275.0, -281.0];
const ROUTE_REST_BEFORE_SECONDS: f32 = 1.0;
const ROUTE_FORWARD_HELD_SECONDS: f32 = 1.94;
const ROUTE_REST_AFTER_SECONDS: f32 = 7.0;

fn ticks_of(seconds: f32) -> u32 {
    (seconds / FIXED_DT).round() as u32
}

fn hinge_anchor(sim: &SimWorld, joint: ImpulseJointHandle) -> Vec3 {
    let world = &sim.physics.world;
    let joint = world.impulse_joints.get(joint).expect("the joint exists");
    (world.bodies[joint.body1()].position() * joint.data.local_frame1).translation
}

/// The x of the plane through the two hinges nearest to `from` among those west of it.
fn hinge_plane_x_west_of(sim: &SimWorld, from: Vec3) -> f32 {
    let mut hinges: Vec<Vec3> = sim
        .physics
        .world
        .impulse_joints
        .iter()
        .map(|(handle, _)| hinge_anchor(sim, handle))
        .filter(|anchor| anchor.x < from.x)
        .collect();
    hinges.sort_by(|a, b| a.distance(from).total_cmp(&b.distance(from)));
    assert!(hinges.len() >= 2, "fewer than two hinges west of the spawn");
    (hinges[0].x + hinges[1].x) / 2.0
}

/// Where the player's capsule comes to rest against the first non-dynamic body west of `from`:
/// the capsule's own cast, stopped at the controller's offset from that body's surface.
fn rest_x_against_the_next_static_body(sim: &SimWorld, from: Vec3) -> f32 {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let (_, hit) = sim
        .physics
        .world
        .query_pipeline_with_filter(static_scene_query_filter(false))
        .cast_shape(
            &Pose::from_translation(from),
            Vec3::NEG_X,
            &capsule,
            ShapeCastOptions {
                target_distance: OFFSET,
                stop_at_penetration: false,
                max_time_of_impact: CELL_SIZE_WORLD,
                compute_impact_geometry_on_penetration: true,
            },
        )
        .expect("a non-dynamic body lies west of the spawn");
    from.x - hit.time_of_impact
}

struct RouteRun {
    crossed_the_plane: bool,
    plane_x: f32,
    rest_x: f32,
    predicted_rest_x: f32,
}

/// A player in the whole cell runs west from `spawn_y_game` by holding forward at the default
/// pace, releases it and rests.
fn run_the_route_line(spawn_y_game: f32) -> RouteRun {
    let (batch, baked) = interior_collision(VAULT_111_CRYO);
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
    let spawn =
        bethesda_space::position_to_engine(ROUTE_SPAWN_X_GAME, spawn_y_game, ROUTE_SPAWN_Z_GAME);
    sim.apply(SimCommand::SpawnPlayer { pos: spawn });
    tick(&mut sim, 1);
    let plane_x = hinge_plane_x_west_of(&sim, spawn);
    let predicted_rest_x = rest_x_against_the_next_static_body(&sim, position(&sim));

    let west_yaw = Vec3::NEG_X.z.atan2(Vec3::NEG_X.x);
    let key_down = ticks_of(ROUTE_REST_BEFORE_SECONDS);
    let key_up = key_down + ticks_of(ROUTE_FORWARD_HELD_SECONDS);
    let total = key_up + ticks_of(ROUTE_REST_AFTER_SECONDS);
    let mut crossed_the_plane = false;
    for step in 0..total {
        if step == key_down {
            hold(&mut sim, running(west_yaw));
        }
        if step == key_up {
            hold(&mut sim, PlayerInput::default());
        }
        tick(&mut sim, 1);
        crossed_the_plane |= position(&sim).x < plane_x;
    }
    RouteRun {
        crossed_the_plane,
        plane_x,
        rest_x: position(&sim).x,
        predicted_rest_x,
    }
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn a_player_running_each_route_line_passes_the_gate_and_rests_against_the_next_obstacle() {
    for spawn_y_game in ROUTE_LINES_Y_GAME {
        let run = run_the_route_line(spawn_y_game);
        println!(
            "route line y {spawn_y_game} game: hinge plane x {} game, rest x {} game, rest predicted against the next static body {} game",
            run.plane_x * bethesda_space::UNITS_FROM_ENGINE,
            run.rest_x * bethesda_space::UNITS_FROM_ENGINE,
            run.predicted_rest_x * bethesda_space::UNITS_FROM_ENGINE,
        );
        assert!(
            run.crossed_the_plane,
            "route line y {spawn_y_game} game: the capsule never passed the hinge plane at x {} game; it rests at x {} game",
            run.plane_x * bethesda_space::UNITS_FROM_ENGINE,
            run.rest_x * bethesda_space::UNITS_FROM_ENGINE,
        );
        assert!(
            (run.rest_x - run.predicted_rest_x).abs() <= OFFSET,
            "route line y {spawn_y_game} game: the capsule rests at x {} game, not within the controller's offset of the next static body at x {} game",
            run.rest_x * bethesda_space::UNITS_FROM_ENGINE,
            run.predicted_rest_x * bethesda_space::UNITS_FROM_ENGINE,
        );
    }
}
