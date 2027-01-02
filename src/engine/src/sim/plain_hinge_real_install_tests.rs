//! The plain hinge models of an installation become the bodies and joints of their sidecars in the
//! sim, and a player running at the default pace gets through the two-leaf gate. Ignored by default:
//! they need the conversion with extractor version 5.
//!
//! The models, the base objects placing them and the cells holding those are found at run time;
//! the route walk selects its gate by reference.

use std::{fmt, sync::Arc};

use glam::{Quat, Vec3};
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::details::ShapeCastOptions;
use rapier3d::prelude::{Capsule, ColliderHandle, ImpulseJointHandle, Pose, QueryFilter};

use super::collision::{CellColliderBatch, ObjectColliderGroup};
use super::commands::{PlayerInput, SimCommand};
use super::mirror::{mover_scene_query_filter, scene_query_filter};
use super::player::{CENTER_ABOVE_FEET, PLAYER_SHAPE, WALKING_LIMITS};
use super::test_world::{hold, position, running, tick};
use super::{EyeHeights, FIXED_DT, PlayerMovement, SimWorld, WorldClock};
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
        let (batch, _) = interior_collision(&cell);
        for group in &batch.objects {
            if models.iter().any(|model| model.path == group.path) && !group.placements.is_empty() {
                assert!(
                    group.ragdoll_sidecar.is_some(),
                    "{}: {} placements without a ragdoll sidecar in {cell}",
                    group.path,
                    group.placements.len()
                );
                if let Some(at) = pending.iter().position(|model| model.path == group.path) {
                    placed.push(Placed {
                        model: pending.remove(at),
                        cell: cell.clone(),
                    });
                }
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
    sim_with_batch(Arc::new(batch), baked)
}

fn sim_with_batch(batch: Arc<CellColliderBatch>, baked: BakedCellColliders) -> SimWorld {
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
fn plain_hinge_models_placed_in_interiors_build_the_bodies_and_hinges_of_their_sidecars() {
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
const CENTER_LINE_FRACTION: f32 = 0.5;
// Flank spacing, travel margins and settling time are choices for this test.
const FLANK_LINE_DISTANCE_FROM_CENTER_FRACTION: f32 = 0.15;
const LINES_ACROSS_OPENING: [f32; 3] = [
    CENTER_LINE_FRACTION - FLANK_LINE_DISTANCE_FROM_CENTER_FRACTION,
    CENTER_LINE_FRACTION,
    CENTER_LINE_FRACTION + FLANK_LINE_DISTANCE_FROM_CENTER_FRACTION,
];
const START_DISTANCE_FOR_ACCELERATION_IN_LEAF_LENGTHS: f32 = 2.0;
const WALK_DISTANCE_BEYOND_GATE_IN_LEAF_LENGTHS: f32 = 2.0;
const WALK_TIME_MARGIN_FOR_ACCELERATION_SECONDS: f32 = 1.0;
const REST_TIME_FOR_SETTLING_SECONDS: f32 = 7.0;

fn ticks_of(seconds: f32) -> u32 {
    (seconds / FIXED_DT).ceil() as u32
}

fn gate_cell(models: &[PlainHingeModel]) -> String {
    interior_cells_placing(models)
        .into_iter()
        .find(|cell| {
            let (batch, _) = interior_collision(cell);
            batch.objects.iter().any(|group| {
                group
                    .placements
                    .iter()
                    .any(|placement| placement.ref_key.as_deref() == Some(GATE_REFERENCE))
            })
        })
        .expect("the two-leaf gate has an interior placement")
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

#[derive(Debug)]
enum StartRefusal {
    Overlap(String),
    NoFloor,
    OpeningFloor(Box<StartRefusal>),
    DifferentFloor(f32),
    Obstacle {
        reference: String,
        distance: f32,
        normal: Vec3,
    },
}

impl fmt::Display for StartRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overlap(reference) => write!(f, "start overlaps reference {reference}"),
            Self::NoFloor => write!(f, "no walkable floor"),
            Self::OpeningFloor(reason) => write!(f, "opening floor: {reason}"),
            Self::DifferentFloor(difference) => {
                write!(f, "other floor, height difference {difference}")
            }
            Self::Obstacle {
                reference,
                distance,
                normal,
            } => {
                write!(
                    f,
                    "approach obstacle reference {reference}, distance {distance}, normal {normal}"
                )
            }
        }
    }
}

fn collider_reference(sim: &SimWorld, collider: ColliderHandle) -> String {
    sim.physics
        .describe_collider(collider)
        .and_then(|(_, reference)| reference)
        .unwrap_or_else(|| "unattributed".to_owned())
}

fn free_floor(
    sim: &SimWorld,
    feet: Vec3,
    search_distance: f32,
    static_only: bool,
) -> Result<Vec3, StartRefusal> {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let queries = sim
        .physics
        .world
        .query_pipeline_with_filter(if static_only {
            mover_scene_query_filter(true, true)
        } else {
            scene_query_filter()
        });
    let origin = feet + Vec3::Y * CENTER_ABOVE_FEET;
    if let Some((collider, _)) = queries
        .intersect_shape(Pose::from_translation(origin), &capsule)
        .next()
    {
        return Err(StartRefusal::Overlap(collider_reference(sim, collider)));
    }
    let (_, hit) = queries
        .cast_shape(
            &Pose::from_translation(origin),
            Vec3::NEG_Y,
            &capsule,
            ShapeCastOptions {
                target_distance: WALKING_LIMITS.offset,
                stop_at_penetration: true,
                max_time_of_impact: search_distance,
                compute_impact_geometry_on_penetration: true,
            },
        )
        .ok_or(StartRefusal::NoFloor)?;
    if hit.normal1.y < WALKING_LIMITS.max_slope_climb.cos() || hit.time_of_impact <= 0.0 {
        return Err(StartRefusal::NoFloor);
    }
    let centre = origin - Vec3::Y * hit.time_of_impact;
    if let Some((collider, _)) = queries
        .intersect_shape(Pose::from_translation(centre), &capsule)
        .next()
    {
        return Err(StartRefusal::Overlap(collider_reference(sim, collider)));
    }
    Ok(centre - Vec3::Y * CENTER_ABOVE_FEET)
}

struct RestContact {
    gap: f32,
    normal: Vec3,
    model: String,
    reference: String,
    static_pass: bool,
}

fn contacts_in_direction(
    sim: &SimWorld,
    rest: Vec3,
    direction: Vec3,
    distance: f32,
) -> Vec<RestContact> {
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    let world = &sim.physics.world;
    let mut contacts = Vec::new();
    for (handle, _) in world.colliders.iter() {
        let only_this = |candidate: ColliderHandle, _: &_| candidate == handle;
        for (mut filter, static_pass) in [
            (mover_scene_query_filter(true, true), true),
            (sim.physics.player_dynamic_filter(), false),
        ] {
            filter.predicate = Some(&only_this);
            let Some((collider, hit)) = world.query_pipeline_with_filter(filter).cast_shape(
                &Pose::from_translation(rest),
                direction,
                &capsule,
                ShapeCastOptions {
                    target_distance: 0.0,
                    stop_at_penetration: false,
                    max_time_of_impact: distance,
                    compute_impact_geometry_on_penetration: true,
                },
            ) else {
                continue;
            };
            let (model, reference) = sim
                .physics
                .describe_collider(collider)
                .unwrap_or_else(|| ("unattributed".to_owned(), None));
            contacts.push(RestContact {
                gap: hit.time_of_impact,
                normal: hit.normal1,
                model,
                reference: reference.unwrap_or_else(|| "none".to_owned()),
                static_pass,
            });
        }
    }
    contacts
}

fn approach_start(
    sim: &SimWorld,
    line: Vec3,
    side: Vec3,
    distance: f32,
) -> Result<Vec3, StartRefusal> {
    let opening_floor = free_floor(sim, line, distance, true)
        .map_err(|reason| StartRefusal::OpeningFloor(Box::new(reason)))?;
    let spawn = free_floor(sim, line + side * distance, distance, false)?;
    let difference = (spawn.y - opening_floor.y).abs();
    if difference > WALKING_LIMITS.step_up {
        return Err(StartRefusal::DifferentFloor(difference));
    }
    if let Some(contact) = contacts_in_direction(
        sim,
        spawn + Vec3::Y * (CENTER_ABOVE_FEET + WALKING_LIMITS.step_up),
        -side,
        distance,
    )
    .into_iter()
    .filter(|contact| {
        contact.static_pass
            && contact.reference != GATE_REFERENCE
            && contact.normal.y < WALKING_LIMITS.max_slope_climb.cos()
    })
    .min_by(|a, b| a.gap.total_cmp(&b.gap))
    {
        return Err(StartRefusal::Obstacle {
            reference: contact.reference,
            distance: contact.gap,
            normal: contact.normal,
        });
    }
    Ok(spawn)
}

fn leaf_turn_requirements(
    sim: &SimWorld,
    hinges: &[ImpulseJointHandle; 2],
    spawn: Vec3,
    direction: Vec3,
    axis: Vec3,
    distance: f32,
) -> Vec<(ImpulseJointHandle, f32)> {
    let world = &sim.physics.world;
    let [low, high] = PLAYER_SHAPE.segment();
    let capsule = Capsule::new(low, high, PLAYER_SHAPE.radius());
    hinges.iter().filter_map(|&hinge| {
        let joint = world.impulse_joints.get(hinge).expect("the joint exists");
        let body = &world.bodies[joint.body2()];
        let overlaps = body.colliders().iter().any(|&collider| {
            let only_leaf = |handle: ColliderHandle, _: &_| handle == collider;
            let filter = QueryFilter { predicate: Some(&only_leaf), ..QueryFilter::default() };
            world.query_pipeline_with_filter(filter).cast_shape(
                &Pose::from_translation(spawn + Vec3::Y * CENTER_ABOVE_FEET),
                direction,
                &capsule,
                ShapeCastOptions {
                    target_distance: 0.0,
                    stop_at_penetration: true,
                    max_time_of_impact: distance,
                    compute_impact_geometry_on_penetration: true,
                },
            ).is_some()
        });
        if !overlaps { return None; }
        let align = Pose::from_parts(Vec3::ZERO, Quat::from_rotation_arc(direction, Vec3::Z));
        let bounds = body.colliders().iter().map(|&handle| {
            let collider = &world.colliders[handle];
            collider.shape().compute_aabb(&(align * *collider.position()))
        })
            .reduce(|a, b| a.merged(&b)).expect("gate leaf has a collider");
        let half_thickness = bounds.half_extents().z;
        let hinge_distance = (spawn - hinge_anchor(sim, hinge)).dot(axis).abs();
        let radius = PLAYER_SHAPE.radius();
        let clearance = radius + half_thickness;
        assert!(hinge_distance > clearance, "line cannot clear hinge: distance {hinge_distance}, half thickness {half_thickness}, radius {radius}");
        Some((hinge, (clearance / hinge_distance).asin()))
    }).collect()
}

fn route_sim(cell: &str) -> SimWorld {
    let (batch, baked) = interior_collision(cell);
    sim_with_batch(batch, baked)
}

#[test]
#[ignore = "needs the conversion with extractor version 5"]
fn a_player_running_each_route_line_passes_the_gate_and_rests_against_the_next_obstacle() {
    let models = plain_hinge_models();
    let cell = gate_cell(&models);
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
    let mut sides = Vec::new();
    let mut diagnostics = Vec::new();
    for side in [perpendicular, -perpendicular] {
        let mut starts = Vec::new();
        for fraction in LINES_ACROSS_OPENING {
            match approach_start(
                &geometry,
                line_point(fraction),
                side,
                length * START_DISTANCE_FOR_ACCELERATION_IN_LEAF_LENGTHS,
            ) {
                Ok(spawn) => {
                    diagnostics.push(format!("side {side}, line {fraction}: qualifies"));
                    starts.push(spawn);
                }
                Err(reason) => diagnostics.push(format!("side {side}, line {fraction}: {reason}")),
            }
        }
        if starts.len() == LINES_ACROSS_OPENING.len() {
            sides.push((side, starts));
        }
    }
    assert!(
        !sides.is_empty(),
        "precondition: no side has free starts and unobstructed approaches for all {} lines: {}",
        LINES_ACROSS_OPENING.len(),
        diagnostics.join("; ")
    );
    for (approach, starts) in sides {
        let direction = -approach;
        let yaw = direction.z.atan2(direction.x);
        let run_seconds = length
            * (START_DISTANCE_FOR_ACCELERATION_IN_LEAF_LENGTHS
                + WALK_DISTANCE_BEYOND_GATE_IN_LEAF_LENGTHS)
            / PlayerMovement::default().standing.run.forward
            + WALK_TIME_MARGIN_FOR_ACCELERATION_SECONDS;
        for (line_index, (fraction, spawn)) in
            LINES_ACROSS_OPENING.into_iter().zip(starts).enumerate()
        {
            let mut sim = route_sim(&cell);
            let hinges = gate_hinges(&sim);
            let requirements = leaf_turn_requirements(
                &sim,
                &hinges,
                spawn,
                direction,
                axis,
                length
                    * (START_DISTANCE_FOR_ACCELERATION_IN_LEAF_LENGTHS
                        + WALK_DISTANCE_BEYOND_GATE_IN_LEAF_LENGTHS),
            );
            let required_leaf_count = if line_index == LINES_ACROSS_OPENING.len() / 2 {
                hinges.len()
            } else {
                1
            };
            assert!(
                requirements.len() >= required_leaf_count,
                "line {fraction}, approach {approach}: {} leaves overlap the closed path; need {required_leaf_count}",
                requirements.len()
            );
            let mut turns: Vec<_> = requirements
                .into_iter()
                .map(|(hinge, required)| {
                    let joint = sim
                        .physics
                        .world
                        .impulse_joints
                        .get(hinge)
                        .expect("the joint exists");
                    let body = joint.body2();
                    (
                        body,
                        *sim.physics.world.bodies[body].rotation(),
                        required,
                        0.0_f32,
                    )
                })
                .collect();
            sim.apply(SimCommand::SpawnPlayer { pos: spawn });
            tick(&mut sim, 2);
            hold(&mut sim, running(yaw));
            let mut crossed = false;
            for _ in 0..ticks_of(run_seconds) {
                tick(&mut sim, 1);
                crossed |= (position(&sim) - plane).dot(direction) > 0.0;
                for (body, start, _, max_turn) in &mut turns {
                    *max_turn = max_turn
                        .max(start.angle_between(*sim.physics.world.bodies[*body].rotation()));
                }
            }
            for (_, _, required, actual) in turns {
                assert!(
                    actual >= required,
                    "line {fraction}, approach {approach}: leaf turned {actual} radians, needs {required}"
                );
            }
            hold(&mut sim, PlayerInput::default());
            tick(&mut sim, ticks_of(REST_TIME_FOR_SETTLING_SECONDS));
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
            let contact_band_including_controller_gap_variation =
                WALKING_LIMITS.offset + WALKING_LIMITS.offset;
            let minimum_dot_for_more_backward_than_sideways = std::f32::consts::FRAC_1_SQRT_2;
            let contacts = contacts_in_direction(
                &sim,
                rest,
                direction,
                contact_band_including_controller_gap_variation,
            );
            let blocking = contacts.iter().filter(|contact| {
                contact.normal.dot(-direction) > minimum_dot_for_more_backward_than_sideways
                    && contact.normal.y.abs() < WALKING_LIMITS.max_slope_climb.cos()
            });
            let closest = contacts.iter().min_by(|a, b| a.gap.total_cmp(&b.gap));
            let other = blocking
                .filter(|contact| contact.static_pass && contact.reference != GATE_REFERENCE)
                .min_by(|a, b| a.gap.total_cmp(&b.gap));
            assert!(
                other.is_some(),
                "line {fraction}, approach {approach}: no static non-gate blocking contact within {}, minimum facing dot {}, closest {:?}, rest {rest}",
                contact_band_including_controller_gap_variation,
                minimum_dot_for_more_backward_than_sideways,
                closest.map(|c| (&c.model, &c.reference, c.gap, c.normal))
            );
        }
    }
}
