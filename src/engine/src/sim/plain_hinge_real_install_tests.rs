//! The plain hinge models of an installation (gates, a mirror ball, a fan light) become the bodies
//! and joints of their sidecars in the sim, and a player running at the default pace gets through the
//! two-leaf gate. Ignored by default: they need the conversion with extractor version 5.
//!
//! The models, the base objects placing them and the cells holding those are found at run time;
//! the route walk selects its gate by reference.

use std::sync::Arc;

use glam::Vec3;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::details::ShapeCastOptions;
use rapier3d::prelude::{Capsule, ImpulseJointHandle, Pose};

use super::collision::{CellColliderBatch, ObjectColliderGroup};
use super::commands::{PlayerInput, SimCommand};
use super::mirror::{scene_query_filter, static_scene_query_filter};
use super::player::{CENTER_ABOVE_FEET, PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{hold, position, running, tick};
use super::{EyeHeights, FIXED_DT, PlayerMovement, SimWorld, WorldClock};
use crate::assets::db::test_support::installed_database_path;
use crate::rendering::world_streamer::real_install::{
    PlainHingeModel, interior_cells_placing, interior_collision, plain_hinge_models,
};
use crate::sim::bake::BakedCellColliders;

/// A listed model and an interior cell that holds a placement of it.
struct Placed<'a> {
    model: &'a PlainHingeModel,
    cell: String,
}

/// The first interior cell holding each of `models`.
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
    }
}

const GATE_REFERENCE: &str = "02FE24:Fallout4.esm";
const LINE_FRACTIONS: [f32; 3] = [0.35, 0.5, 0.65];
const START_LEAF_LENGTHS: f32 = 2.0;
const BEYOND_PLANE_LEAF_LENGTHS: f32 = 2.0;
const HOLD_SETTLING_MARGIN_SECONDS: f32 = 1.0;
const REST_SECONDS: f32 = 7.0;
const RESTING_BAND_IN_OFFSETS: f32 = 2.0;

fn ticks_of(seconds: f32) -> u32 {
    (seconds / FIXED_DT).ceil() as u32
}

fn gate_cell() -> String {
    let path = installed_database_path().replace('\\', "/");
    let uri = format!("file:{path}?mode=ro&immutable=1");
    let db = rusqlite::Connection::open_with_flags(
        uri,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .expect("open the installed database read-only");
    db.query_row(
        "SELECT cell_form_key FROM placed_objects WHERE form_key = ?1",
        [GATE_REFERENCE],
        |row| row.get::<_, String>(0),
    )
    .expect("the two-leaf gate has a placement and a cell")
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

/// The two hinges belonging to the selected placement.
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

fn leaf_length(sim: &SimWorld, hinges: &[ImpulseJointHandle; 2], axis: Vec3) -> f32 {
    let world = &sim.physics.world;
    hinges
        .iter()
        .map(|hinge| {
            let joint = world.impulse_joints.get(*hinge).expect("the joint exists");
            let bounds = world.bodies[joint.body2()]
                .colliders()
                .iter()
                .map(|&collider| world.colliders[collider].compute_aabb())
                .reduce(|a, b| a.merged(&b))
                .expect("each gate leaf has a collider");
            2.0 * bounds.half_extents().dot(axis.abs())
        })
        .sum::<f32>()
        / hinges.len() as f32
}

fn free_floor(sim: &SimWorld, point: Vec3, search_height: f32) -> Option<Vec3> {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let queries = sim
        .physics
        .world
        .query_pipeline_with_filter(scene_query_filter());
    let origin = point + Vec3::Y * search_height;
    let (_, hit) = queries.cast_shape(
        &Pose::from_translation(origin),
        Vec3::NEG_Y,
        &capsule,
        ShapeCastOptions {
            target_distance: WALKING_LIMITS.offset,
            stop_at_penetration: true,
            max_time_of_impact: search_height * 2.0,
            compute_impact_geometry_on_penetration: true,
        },
    )?;
    if hit.normal1.y < WALKING_LIMITS.max_slope_climb.cos() || hit.time_of_impact <= 0.0 {
        return None;
    }
    let centre = origin - Vec3::Y * hit.time_of_impact;
    if queries
        .intersect_shape(Pose::from_translation(centre), &capsule)
        .next()
        .is_some()
    {
        return None;
    }
    Some(centre - Vec3::Y * CENTER_ABOVE_FEET)
}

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

fn contact_in_direction(sim: &SimWorld, rest: Vec3, direction: Vec3) -> Option<RestContact> {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let (collider, hit) = sim
        .physics
        .world
        .query_pipeline_with_filter(static_scene_query_filter(false))
        .cast_shape(
            &Pose::from_translation(rest),
            direction,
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

fn route_sim(cell: &str) -> SimWorld {
    let (batch, baked) = interior_collision(cell);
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
    tick(&mut sim, 2);
    sim
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn a_player_running_each_route_line_passes_the_gate_and_rests_against_the_next_obstacle() {
    let gate_models: Vec<String> = plain_hinge_models()
        .iter()
        .map(|model| file_stem(&model.path))
        .collect();
    let cell = gate_cell();
    let geometry = route_sim(&cell);
    let hinges = gate_hinges(&geometry);
    let mut anchors = hinges.map(|hinge| hinge_anchor(&geometry, hinge));
    if (anchors[0].x, anchors[0].z) > (anchors[1].x, anchors[1].z) {
        anchors.swap(0, 1);
    }
    let opening = Vec3::new(
        anchors[1].x - anchors[0].x,
        0.0,
        anchors[1].z - anchors[0].z,
    );
    assert!(
        opening.length() > PLAYER_SHAPE.radius() * 2.0,
        "gate hinges do not define an opening: {anchors:?}"
    );
    let axis = opening.normalize();
    let perpendicular = Vec3::new(-axis.z, 0.0, axis.x);
    let length = leaf_length(&geometry, &hinges, axis);
    assert!(length > 0.0, "gate leaves have no length: {length}");
    let plane = (anchors[0] + anchors[1]) * 0.5;
    let line_point = |fraction: f32| anchors[0] + opening * fraction;
    let search_height = length + CENTER_ABOVE_FEET;
    // Prefer the positive perpendicular side when both sides have free floor.
    let (approach, starts) = [perpendicular, -perpendicular].into_iter().find_map(|side| {
        LINE_FRACTIONS.into_iter().map(|fraction| {
            free_floor(&geometry, line_point(fraction) + side * length * START_LEAF_LENGTHS, search_height)
        }).collect::<Option<Vec<_>>>().map(|starts| (side, starts))
    }).expect("precondition: every start must be free and on walkable floor on one side of the two-leaf gate");
    let direction = -approach;
    let yaw = direction.z.atan2(direction.x);
    let run_seconds = length * (START_LEAF_LENGTHS + BEYOND_PLANE_LEAF_LENGTHS)
        / PlayerMovement::default().standing.run.forward
        + HOLD_SETTLING_MARGIN_SECONDS;
    for (fraction, spawn) in LINE_FRACTIONS.into_iter().zip(starts) {
        let mut sim = route_sim(&cell);
        sim.apply(SimCommand::SpawnPlayer { pos: spawn });
        tick(&mut sim, 2);
        hold(&mut sim, running(yaw));
        let mut crossed = false;
        for _ in 0..ticks_of(run_seconds) {
            tick(&mut sim, 1);
            crossed |= (position(&sim) - plane).dot(direction) > 0.0;
        }
        hold(&mut sim, PlayerInput::default());
        tick(&mut sim, ticks_of(REST_SECONDS));
        let rest = position(&sim);
        tick(&mut sim, 1);
        let displacement = position(&sim).distance(rest);
        assert!(
            crossed,
            "line {fraction}: never crossed plane {plane}, start {spawn}, rest {rest}, direction {direction}"
        );
        assert!(
            displacement <= WALKING_LIMITS.offset,
            "line {fraction}: player did not rest at {rest}, displacement {displacement}"
        );
        let contact = contact_in_direction(&sim, rest, direction).unwrap_or_else(|| {
            panic!("line {fraction}: no body in contact band at rest {rest}, direction {direction}")
        });
        assert!(
            contact.reference != GATE_REFERENCE
                && !gate_models.contains(&file_stem(&contact.model)),
            "line {fraction}: rested against the gate: {} {}, gap {}, normal {}, rest {rest}",
            contact.model,
            contact.reference,
            contact.gap,
            contact.normal
        );
        assert!(
            contact.normal.dot(-direction) > 0.0
                && contact.normal.y.abs() < WALKING_LIMITS.max_slope_climb.cos(),
            "line {fraction}: contact {} {} is floor or faces away: normal {}, gap {}, rest {rest}",
            contact.model,
            contact.reference,
            contact.normal,
            contact.gap
        );
    }
}
