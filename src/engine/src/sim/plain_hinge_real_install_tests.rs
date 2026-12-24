//! The plain hinge models of an installation (gates, a mirror ball, a fan light) become the bodies
//! and joints of their sidecars in the sim, and a walking player gets through a gate. Ignored by
//! default: they need the conversion with extractor version 5.
//!
//! The models, the base objects placing them and the cells holding those are all found at run
//! time; nothing here names a cell, a position or a duration.

use std::sync::Arc;

use glam::Vec3;

use super::collision::{CellColliderBatch, ObjectColliderGroup, PrimitiveCollider};
use super::commands::SimCommand;
use super::player::RADIUS;
use super::ragdoll::MOVED_TRANSLATION;
use super::test_world::{hold, position, running, tick};
use super::{CELL_SIZE_WORLD, EyeHeights, FIXED_DT, PlayerMovement, SimWorld, WorldClock};
use crate::rendering::world_streamer::real_install::{
    PlainHingeModel, interior_cells_placing, interior_collision, plain_hinge_models,
};
use crate::sim::bake::BakedCellColliders;

const TICKS_PER_SECOND: u32 = (1.0 / FIXED_DT + 0.5) as u32;

/// The sim has no input that selects walking, so the player runs at the speed of the walk: the
/// standing run speeds are the walk speeds, as in the gait tests of the player.
fn walking_pace() -> PlayerMovement {
    let mut movement = PlayerMovement::default();
    movement.standing.run = movement.standing.walk;
    movement
}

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
fn sim_holding(group: ObjectColliderGroup, baked: BakedCellColliders, floor: bool) -> SimWorld {
    let mut batch = CellColliderBatch::default();
    if floor {
        let top = group.placements[0].translation;
        batch.primitives.push(PrimitiveCollider {
            ref_key: "floor".to_owned(),
            translation: top - Vec3::Y * RADIUS,
            rotation: glam::Quat::IDENTITY,
            half_extents: Vec3::new(CELL_SIZE_WORLD, RADIUS, CELL_SIZE_WORLD),
        });
    }
    batch.objects.push(group);
    let mut sim = SimWorld::new(walking_pace(), EyeHeights::default(), WorldClock::fixture());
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
        let sim = sim_holding(group, baked, false);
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

/// The line a player takes through a gate: perpendicular to its hinge axis and to the line from
/// one hinge to the next, through their middle. Returns the middle, the direction and the reach of
/// the leaves from that middle (the floor has no body and does not count).
fn gate_line(sim: &SimWorld) -> (Vec3, Vec3, f32) {
    let world = &sim.physics.world;
    let hinges: Vec<(Vec3, Vec3)> = world
        .impulse_joints
        .iter()
        .map(|(_, joint)| {
            let frame = world.bodies[joint.body1()].position() * joint.data.local_frame1;
            (frame.translation, frame.rotation * Vec3::X)
        })
        .collect();
    let middle = hinges.iter().map(|(at, _)| *at).sum::<Vec3>() / hinges.len() as f32;
    let axis = hinges[0].1;
    let opening = hinges[1].0 - hinges[0].0;
    let across = axis.cross(opening);
    let direction = Vec3::new(across.x, 0.0, across.z).normalize_or_zero();
    assert_ne!(direction, Vec3::ZERO, "the hinges do not span an opening");
    let reach = world
        .colliders
        .iter()
        .filter(|(_, collider)| collider.parent().is_some())
        .map(|(_, collider)| {
            let aabb = collider.compute_aabb();
            (aabb.center() - middle).length() + aabb.half_extents().length()
        })
        .fold(0.0_f32, f32::max);
    (middle, direction, reach)
}

struct Gate {
    floor: f32,
    middle: Vec3,
    direction: Vec3,
    reach: f32,
}

struct Walk {
    passed: bool,
    covered: f32,
}

/// Runs a player at the gate from `reach` and two capsule radii before its middle along
/// `direction` until it is a radius beyond the gate plane, or gains less than `MOVED_TRANSLATION`
/// along the line over a second. The walk ends because the net gain per second is bounded below
/// and the distance to the plane is finite. The player moves at the walk speed (see
/// `walking_pace`).
fn walk_at(mut sim: SimWorld, gate: &Gate) -> Walk {
    let start = gate.middle - gate.direction * (gate.reach + 2.0 * RADIUS);
    sim.apply(SimCommand::SpawnPlayer {
        pos: Vec3::new(start.x, gate.floor + RADIUS, start.z),
    });
    tick(&mut sim, TICKS_PER_SECOND);
    hold(&mut sim, running(gate.direction.z.atan2(gate.direction.x)));
    let along = |sim: &SimWorld| (position(sim) - gate.middle).dot(gate.direction);
    let (mut covered, mut last) = (0.0_f32, position(&sim));
    let mut second_start = along(&sim);
    loop {
        for _ in 0..TICKS_PER_SECOND {
            tick(&mut sim, 1);
            covered += position(&sim).distance(last);
            last = position(&sim);
            if along(&sim) > RADIUS {
                return Walk {
                    passed: true,
                    covered,
                };
            }
        }
        if along(&sim) - second_start < MOVED_TRANSLATION {
            return Walk {
                passed: false,
                covered,
            };
        }
        second_start = along(&sim);
    }
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn a_player_gets_through_every_placed_gate_only_by_pushing_its_leaves_open() {
    let models: Vec<PlainHingeModel> = plain_hinge_models()
        .into_iter()
        .filter(|model| model.hinges >= 2)
        .collect();
    assert!(
        !models.is_empty(),
        "no converted gate holds two plain hinges"
    );
    let placed = placed_in_an_interior(&models);
    assert!(
        !placed.is_empty(),
        "none of the {} listed gates is placed in an interior",
        models.len()
    );
    for placed in &placed {
        let path = &placed.model.path;
        let (group, baked) = group_of(placed);
        let floor = group.placements[0].translation.y;
        let articulated = sim_holding(group, baked, true);
        let (middle, direction, reach) = gate_line(&articulated);
        let gate = Gate {
            floor,
            middle,
            direction,
            reach,
        };
        let through = walk_at(articulated, &gate);
        assert!(
            through.passed,
            "{path}: the walker is stuck at the articulated gate after covering {}",
            through.covered
        );

        let (mut group, baked) = group_of(placed);
        group.ragdoll_sidecar = None;
        group.dynamic = false;
        group.mass = None;
        let blocked = walk_at(sim_holding(group, baked, true), &gate);
        assert!(
            !blocked.passed,
            "{path}: the walker also gets through the static gate: the walk proves nothing"
        );
        println!(
            "{path}: through the articulated gate after covering {}, stopped at the static one after {}",
            through.covered, blocked.covered
        );
    }
}
