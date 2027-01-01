//! The plain hinge models of an installation (gates, a mirror ball, a fan light) become the bodies
//! and joints of their sidecars in the sim, and a player running at the default pace gets through the
//! gear room gate. Ignored by default: they need the conversion with extractor version 5.
//!
//! The models, the base objects placing them and the cells holding those are found at run time;
//! only the route walk names a cell, a spawn and the durations of its scenario.

use std::sync::Arc;

use glam::{Quat, Vec3};
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::details::ShapeCastOptions;
use rapier3d::prelude::{Capsule, ImpulseJointHandle, Pose};

use super::collision::{CellColliderBatch, ObjectColliderGroup};
use super::commands::{PlayerInput, SimCommand};
use super::mirror::static_scene_query_filter;
use super::player::{PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{hold, position, running, tick};
use super::{EyeHeights, FIXED_DT, PlayerMovement, SimWorld, WorldClock};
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
const GATE_REFERENCE: &str = "02FE24:Fallout4.esm";
const ROUTE_SPAWN_X_GAME: f32 = -3200.0;
const ROUTE_SPAWN_Z_GAME: f32 = 0.0;
const ROUTE_LINES_Y_GAME: [f32; 3] = [-260.0, -275.0, -281.0];
const ROUTE_REST_BEFORE_SECONDS: f32 = 1.0;
const ROUTE_FORWARD_HELD_SECONDS: f32 = 1.94;
const ROUTE_REST_AFTER_SECONDS: f32 = 7.0;
const ROUTE_LEAF_PRINT_REST_TICK: u32 = 100;
/// The leaves are printed after each of the first steps: the ragdoll's fold into its rest pose runs
/// for a few steps after it is built, and this range, the test's own, is longer than that.
const ROUTE_LEAF_PRINT_FIRST_STEPS: u32 = 8;

/// The band within which the capsule counts as resting against a body, in controller offsets: the
/// controller leaves one offset from a surface, the second absorbs the reading of the cast. The
/// weight of the assertion is on which body the cast hits, not on this length.
const RESTING_BAND_IN_OFFSETS: f32 = 2.0;

fn ticks_of(seconds: f32) -> u32 {
    (seconds / FIXED_DT).round() as u32
}

fn hinge_anchor(sim: &SimWorld, joint: ImpulseJointHandle) -> Vec3 {
    let world = &sim.physics.world;
    let joint = world.impulse_joints.get(joint).expect("the joint exists");
    (world.bodies[joint.body1()].position() * joint.data.local_frame1).translation
}

/// The reference of the placement a hinge's leaf is attributed to.
fn placement_of_hinge(sim: &SimWorld, hinge: ImpulseJointHandle) -> Option<String> {
    let world = &sim.physics.world;
    let joint = world.impulse_joints.get(hinge).expect("the joint exists");
    let leaf_collider = *world.bodies[joint.body2()].colliders().first()?;
    sim.physics.describe_collider(leaf_collider)?.1
}

/// The two hinges of the gear room gate, found by the reference of its placement.
fn gate_hinges(sim: &SimWorld) -> [ImpulseJointHandle; 2] {
    let hinges: Vec<ImpulseJointHandle> = sim
        .physics
        .world
        .impulse_joints
        .iter()
        .map(|(handle, _)| handle)
        .filter(|&handle| placement_of_hinge(sim, handle).as_deref() == Some(GATE_REFERENCE))
        .collect();
    let [first, second] = hinges[..] else {
        panic!(
            "expected exactly two hinges of {GATE_REFERENCE}, found {}",
            hinges.len()
        );
    };
    [first, second]
}

/// The x of the plane through the gate's two hinges.
fn hinge_plane_x(sim: &SimWorld, hinges: &[ImpulseJointHandle; 2]) -> f32 {
    hinges
        .map(|hinge| hinge_anchor(sim, hinge).x)
        .iter()
        .sum::<f32>()
        / 2.0
}

/// The leaf of a hinge: its rotation about the hinge axis in radians, its world box in game units
/// (centre and half extents) and its exact linear and angular velocity.
fn leaf_sample(sim: &SimWorld, hinge: ImpulseJointHandle) -> (f32, Vec3, Vec3, Vec3, Vec3) {
    let world = &sim.physics.world;
    let joint = world.impulse_joints.get(hinge).expect("the joint exists");
    let (parent, child) = (&world.bodies[joint.body1()], &world.bodies[joint.body2()]);
    let parent_frame: Quat = *parent.rotation() * joint.data.local_frame1.rotation;
    let child_frame: Quat = *child.rotation() * joint.data.local_frame2.rotation;
    let relative = parent_frame.inverse() * child_frame;
    let angle = 2.0 * relative.x.atan2(relative.w);
    let bounds = child
        .colliders()
        .iter()
        .map(|&collider| world.colliders[collider].compute_aabb())
        .reduce(|bounds, other| bounds.merged(&other))
        .expect("a leaf has a collider");
    let units = bethesda_space::UNITS_FROM_ENGINE;
    (
        angle,
        bethesda_space::position_from_engine(bounds.center()),
        bethesda_space::axes_from_engine(bounds.half_extents()).abs() * units,
        child.linvel(),
        child.angvel(),
    )
}

fn print_leaves(sim: &SimWorld, hinges: &[ImpulseJointHandle; 2], when: &str) {
    for hinge in hinges {
        let (angle, centre, half, linvel, angvel) = leaf_sample(sim, *hinge);
        println!(
            "  leaf at {when}: rotation {angle:.4} rad, box centre {centre} half {half} game, linvel [{:e}, {:e}, {:e}], angvel [{:e}, {:e}, {:e}]",
            linvel.x, linvel.y, linvel.z, angvel.x, angvel.y, angvel.z
        );
    }
}

/// What the capsule at rest touches to its west, as the controller's own cast through the static
/// filter finds it.
struct RestContact {
    gap: f32,
    normal: Vec3,
    model: String,
    reference: String,
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.split('.').next().unwrap_or(name).to_lowercase()
}

/// The first non-dynamic body west of the capsule resting at `rest`, within `RESTING_BAND_IN_OFFSETS`.
/// A capsule held further off every body has no contact.
fn contact_west_of_rest(sim: &SimWorld, rest: Vec3) -> Option<RestContact> {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let (collider, hit) = sim
        .physics
        .world
        .query_pipeline_with_filter(static_scene_query_filter(false))
        .cast_shape(
            &Pose::from_translation(rest),
            Vec3::NEG_X,
            &capsule,
            ShapeCastOptions {
                target_distance: 0.0,
                stop_at_penetration: false,
                max_time_of_impact: WALKING_LIMITS.offset * RESTING_BAND_IN_OFFSETS,
                compute_impact_geometry_on_penetration: true,
            },
        )?;
    let (model, reference) = sim
        .physics
        .describe_collider(collider)
        .unwrap_or_else(|| ("unattributed".to_owned(), None));
    Some(RestContact {
        gap: hit.time_of_impact,
        normal: hit.normal1,
        model,
        reference: reference.unwrap_or_else(|| "none".to_owned()),
    })
}

struct RouteRun {
    crossed_the_plane: bool,
    plane_x: f32,
    rest_x: f32,
    contact: Option<RestContact>,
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
    let hinges = gate_hinges(&sim);
    let plane_x = hinge_plane_x(&sim, &hinges);

    let west_yaw = Vec3::NEG_X.z.atan2(Vec3::NEG_X.x);
    let key_down = ticks_of(ROUTE_REST_BEFORE_SECONDS);
    let key_up = key_down + ticks_of(ROUTE_FORWARD_HELD_SECONDS);
    let total = key_up + ticks_of(ROUTE_REST_AFTER_SECONDS);
    let mut crossed_the_plane = false;
    for step in 0..total {
        if step == key_down {
            print_leaves(&sim, &hinges, "key-down, before the first step with input");
            hold(&mut sim, running(west_yaw));
        }
        if step == key_up {
            hold(&mut sim, PlayerInput::default());
        }
        tick(&mut sim, 1);
        if step < ROUTE_LEAF_PRINT_FIRST_STEPS {
            print_leaves(&sim, &hinges, &format!("step {step}"));
        }
        if !crossed_the_plane && position(&sim).x < plane_x {
            crossed_the_plane = true;
            print_leaves(&sim, &hinges, &format!("the plane-crossing tick {step}"));
        }
        if step == key_up + ROUTE_LEAF_PRINT_REST_TICK {
            print_leaves(
                &sim,
                &hinges,
                &format!("rest tick {ROUTE_LEAF_PRINT_REST_TICK}"),
            );
        }
    }
    let rest = position(&sim);
    RouteRun {
        crossed_the_plane,
        plane_x,
        rest_x: rest.x,
        contact: contact_west_of_rest(&sim, rest),
    }
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn a_player_running_each_route_line_passes_the_gate_and_rests_against_the_next_obstacle() {
    let gate_models: Vec<String> = plain_hinge_models()
        .iter()
        .map(|model| file_stem(&model.path))
        .collect();
    for spawn_y_game in ROUTE_LINES_Y_GAME {
        let run = run_the_route_line(spawn_y_game);
        let units = bethesda_space::UNITS_FROM_ENGINE;
        println!(
            "route line y {spawn_y_game} game: hinge plane x {} game, rest x {} game, contact west of the rest: {}",
            run.plane_x * units,
            run.rest_x * units,
            run.contact.as_ref().map_or_else(
                || "none".to_owned(),
                |contact| format!(
                    "{} {} at gap {} game, normal {}",
                    contact.model,
                    contact.reference,
                    contact.gap * units,
                    bethesda_space::axes_from_engine(contact.normal)
                )
            ),
        );
        assert!(
            run.crossed_the_plane,
            "route line y {spawn_y_game} game: the capsule never passed the hinge plane at x {} game; it rests at x {} game",
            run.plane_x * units,
            run.rest_x * units,
        );
        let contact = run.contact.unwrap_or_else(|| {
            panic!(
                "route line y {spawn_y_game} game: the capsule rests at x {} game with no body within the controller's contact band west of it: it is held short of the next obstacle",
                run.rest_x * units
            )
        });
        assert!(
            !gate_models.contains(&file_stem(&contact.model)),
            "route line y {spawn_y_game} game: the capsule rests against the gate's own body {} {} at x {} game",
            contact.model,
            contact.reference,
            run.rest_x * units,
        );
        assert!(
            contact.normal.x > 0.0 && contact.normal.y.abs() < WALKING_LIMITS.max_slope_climb.cos(),
            "route line y {spawn_y_game} game: the body west of the rest, {} {}, is ground or faces away: normal {}",
            contact.model,
            contact.reference,
            bethesda_space::axes_from_engine(contact.normal),
        );
    }
}
