//! The player's mover against the static colliders a ragdoll-capable placement keeps while it is
//! not live, and against the anchored bones once it is: the player stands on the floor beside such
//! a prop, and every other use of those colliders (a drop ray, a sight line, a ray attribution, an
//! NPC body) still meets them.
//!
//! The ragdoll reaches the world the way a cell's ragdoll does: an object group with a sidecar
//! through `AddCellColliders`, so the legacy colliders come from the ragdoll manager itself. The
//! physics centre is set to a far cell, so a ragdoll never goes live behind a test's back; the one
//! live test says so and asserts it.

use std::sync::Arc;

use glam::Vec3;
use serde_json::json;

use super::character_motion::CharacterShape;
use super::collision::{CellColliderBatch, TerrainCollision};
use super::npc_body::NpcBodyId;
use super::physics::test_support::{bake, ground_batch, object_group, placement};
use super::player::WALKING_LIMITS;
use super::test_world::{drop_crate, position, prop_box, tick};
use super::{
    CENTER_ABOVE_FEET, CellGrid, EyeHeights, PlayerMovement, SimCommand, SimWorld, WorldClock,
};

const RAGDOLL_PATH: &str = "meshes\\skeleton.glb";
const RAGDOLL_REF: &str = "0B0001:Fallout4.esm";
const FAR_CELL: CellGrid = (40, 40);
const HOME_CELL: CellGrid = (0, 0);
/// The cell the ragdoll is registered under in the two-cell world, outside the dynamic radius.
const RAGDOLL_CELL: CellGrid = (6, 6);

/// The box the placement's mesh bakes to: what the legacy collider is while the ragdoll is not live.
const LEGACY_AT: Vec3 = Vec3::new(200.0, 3.0, -100.0);
const LEGACY_HALF: Vec3 = Vec3::new(6.0, 3.0, 6.0);
const LEGACY_TOP: f32 = 6.0;
/// The anchored bone of the live ragdoll: a box 30 units along +Z of the placement, same size.
const ANCHOR_OFFSET: Vec3 = Vec3::new(0.0, 0.0, 30.0);
const ANCHOR_AT: Vec3 = Vec3::new(200.0, 3.0, -70.0);
const ANCHOR_TOP: f32 = 6.0;
const FLOOR: f32 = 0.0;

const RAY_ORIGIN_HEIGHT: f32 = 30.0;
const RAY_REACH: f32 = 100.0;
const DROP_HEIGHT_ABOVE_THE_TOP: f32 = 6.0;
const SETTLE_TICKS: u32 = 180;
/// The controller's gap and its rest jitter on flat ground.
const CONTACT: f32 = 0.15;
const RAY_TOLERANCE: f32 = 1.0e-3;
const SAME_PLACE: f32 = 0.5;
const CRATE_HALF_EXTENT: f32 = 0.5;
const CRATE_DROP_HEIGHT: f32 = 4.0;

const NPC: NpcBodyId = NpcBodyId(5);
const NPC_SHAPE: CharacterShape = CharacterShape::upright(12.348, 1.3253);

/// What keeps the sidecar's temp directory alive as long as the world.
struct Ragdoll {
    sim: SimWorld,
    _dir: tempfile::TempDir,
}

fn free_bone() -> serde_json::Value {
    json!({
        "node": "Pelvis", "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
        "rest": { "t": [30.0, 0.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0] },
        "shapes": [{ "type": "sphere", "radius": 0.5 }],
        "node_parent": null,
    })
}

/// An anchored body WITH a shape (a box the size of the legacy one), and a free body.
fn anchored_sidecar() -> serde_json::Value {
    let anchor = json!({
        "node": "Frame", "mass": 0.0, "anchor": true, "damping": [0.0, 0.0],
        "rest": { "t": [ANCHOR_OFFSET.x, ANCHOR_OFFSET.y, ANCHOR_OFFSET.z], "r": [0.0, 0.0, 0.0, 1.0] },
        "shapes": [{ "type": "box", "half_extents": [LEGACY_HALF.x, LEGACY_HALF.y, LEGACY_HALF.z] }],
        "node_parent": null,
    });
    json!({ "version": 2, "bodies": [anchor, free_bone()], "constraints": [] })
}

fn free_sidecar() -> serde_json::Value {
    json!({ "version": 2, "bodies": [free_bone()], "constraints": [] })
}

#[test]
fn physics_diagnostics_emit_live_hinge_with_player_step() {
    use crate::diag::Channel;
    use crate::diag::test_support::{infos, only, with_config};

    let sidecar = json!({
        "version": 2,
        "bodies": [
            {"node": "Frame", "mass": 0.0, "anchor": true, "damping": [0.0, 0.0],
             "rest": {"t": [30.0, 0.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0]},
             "shapes": [], "node_parent": null},
            free_bone()
        ],
        "constraints": [{"type": "hinge", "parent": 0, "child": 1,
            "frame_parent": {"t": [0.0, 0.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0]},
            "frame_child": {"t": [0.0, 0.0, 0.0], "r": [0.0, 0.0, 0.0, 1.0]}}]
    });
    let mut world = world_with_ragdoll(&sidecar, true);
    let _guard = with_config(only(Channel::PhysicsContact));
    let lines = infos(|| world.sim.tick(super::FIXED_DT));
    let player = lines
        .iter()
        .find(|line| line.starts_with("physics-player: "))
        .unwrap();
    let step = player
        .split_whitespace()
        .find(|part| part.starts_with("step="))
        .unwrap();
    assert!(lines.iter().any(|line| line.starts_with("physics-hinge: ")
        && line.split_whitespace().any(|part| part == step)
        && line.contains(RAGDOLL_REF)
        && line.contains("bone=\"Pelvis\"")));
}

/// A flat world whose home cell holds the ragdoll placement at `LEGACY_AT` (legacy shape: a box of
/// `LEGACY_HALF`). `live` puts the physics centre on the home cell, so the ragdoll spawns; without
/// it the centre is a far cell and the placement keeps its legacy colliders.
fn world_with_ragdoll(sidecar: &serde_json::Value, live: bool) -> Ragdoll {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("skeleton.col.json");
    std::fs::write(&path, serde_json::to_vec(sidecar).unwrap()).unwrap();
    let mut batch: CellColliderBatch = ground_batch();
    let mut group = object_group(
        RAGDOLL_PATH,
        vec![placement(RAGDOLL_REF, LEGACY_AT)],
        true,
        Some(6.0),
    );
    group.ragdoll_sidecar = Some(path.to_str().unwrap().to_owned());
    batch.objects.push(group);
    let legacy_shape = prop_box(RAGDOLL_PATH, Vec3::ZERO, LEGACY_HALF).shape;
    let baked = bake(&batch, &[(RAGDOLL_PATH, vec![legacy_shape])]);
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    sim.apply(SimCommand::AddCellColliders {
        grid: HOME_CELL,
        batch: Arc::new(batch),
        baked: Some(baked),
    });
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: if live { HOME_CELL } else { FAR_CELL },
        radius: 1,
    });
    tick(&mut sim, 2);
    Ragdoll { sim, _dir: dir }
}

fn top_distance_from_above(sim: &SimWorld, at: Vec3) -> Option<f32> {
    sim.physics.static_ray_distance(
        Vec3::new(at.x, RAY_ORIGIN_HEIGHT, at.z),
        Vec3::NEG_Y,
        RAY_REACH,
    )
}

/// The precondition of every not-live test: a static collider with the box's top is in the world.
fn assert_legacy_collider_present(sim: &SimWorld) {
    let distance = top_distance_from_above(sim, LEGACY_AT);
    assert!(
        distance.is_some_and(|d| (d - (RAY_ORIGIN_HEIGHT - LEGACY_TOP)).abs() < RAY_TOLERANCE),
        "the legacy collider is not where the test expects it: {distance:?}"
    );
}

fn feet_height(sim: &SimWorld) -> f32 {
    position(sim).y - CENTER_ABOVE_FEET
}

fn drop_player_above(sim: &mut SimWorld, top: Vec3, top_height: f32) {
    sim.apply(SimCommand::SpawnPlayer {
        pos: Vec3::new(top.x, top_height + DROP_HEIGHT_ABOVE_THE_TOP, top.z),
    });
    tick(sim, SETTLE_TICKS);
}

#[test]
fn a_standing_player_rests_on_the_floor_not_on_a_ragdoll_legacy_collider() {
    let mut world = world_with_ragdoll(&free_sidecar(), false);
    assert_legacy_collider_present(&world.sim);

    drop_player_above(&mut world.sim, LEGACY_AT, LEGACY_TOP);

    let at = position(&world.sim);
    assert!(
        (feet_height(&world.sim) - FLOOR).abs() <= CONTACT
            && (at.x - LEGACY_AT.x).abs() <= SAME_PLACE
            && (at.z - LEGACY_AT.z).abs() <= SAME_PLACE,
        "feet at height {}, player at {at} (floor {FLOOR}, legacy top {LEGACY_TOP})",
        feet_height(&world.sim)
    );
}

#[test]
fn an_item_drop_ray_still_hits_a_ragdoll_legacy_collider() {
    let mut world = world_with_ragdoll(&free_sidecar(), false);
    tick(&mut world.sim, 1);

    let distance = top_distance_from_above(&world.sim, LEGACY_AT);

    assert!(
        distance.is_some_and(|d| (d - (RAY_ORIGIN_HEIGHT - LEGACY_TOP)).abs() < RAY_TOLERANCE),
        "{distance:?}"
    );
}

#[test]
fn a_ray_attribution_and_a_sight_check_still_hit_a_ragdoll_legacy_collider() {
    let mut world = world_with_ragdoll(&free_sidecar(), false);
    tick(&mut world.sim, 1);
    assert_legacy_collider_present(&world.sim);
    let above = Vec3::new(LEGACY_AT.x, RAY_ORIGIN_HEIGHT, LEGACY_AT.z);

    let hit = world
        .sim
        .physics
        .ray_attribution(above, Vec3::NEG_Y, RAY_REACH);
    let sees = world.sim.physics.sees_reference(above, RAGDOLL_REF);

    assert_eq!(
        hit.as_ref().and_then(|hit| hit.ref_id.as_deref()),
        Some(RAGDOLL_REF),
        "{:?}",
        hit.as_ref().map(|hit| (&hit.mesh_path, hit.dist))
    );
    assert_eq!(sees, Some(true));
}

#[test]
fn a_standing_player_rests_on_the_floor_not_on_a_live_ragdoll_anchor_bone() {
    let mut world = world_with_ragdoll(&anchored_sidecar(), true);
    tick(&mut world.sim, 10);
    let legacy = top_distance_from_above(&world.sim, LEGACY_AT);
    let anchor = top_distance_from_above(&world.sim, ANCHOR_AT);
    assert!(
        legacy.is_some_and(|d| (d - (RAY_ORIGIN_HEIGHT - FLOOR)).abs() < RAY_TOLERANCE),
        "the ragdoll is not live: the legacy collider is still hit, {legacy:?}"
    );
    assert!(
        anchor.is_some_and(|d| (d - (RAY_ORIGIN_HEIGHT - ANCHOR_TOP)).abs() < RAY_TOLERANCE),
        "no static (Fixed) anchor collider at the expected top: {anchor:?}"
    );

    drop_player_above(&mut world.sim, ANCHOR_AT, ANCHOR_TOP);

    assert!(
        (feet_height(&world.sim) - FLOOR).abs() <= CONTACT,
        "feet at height {} (floor {FLOOR}, anchor top {ANCHOR_TOP})",
        feet_height(&world.sim)
    );
}

#[test]
fn an_npc_body_still_rests_on_a_ragdoll_legacy_collider() {
    let mut world = world_with_ragdoll(&free_sidecar(), false);
    assert_legacy_collider_present(&world.sim);
    world.sim.spawn_npc_body(
        NPC,
        Vec3::new(
            LEGACY_AT.x,
            LEGACY_TOP + DROP_HEIGHT_ABOVE_THE_TOP,
            LEGACY_AT.z,
        ),
        0.0,
        NPC_SHAPE,
        WALKING_LIMITS,
    );

    tick(&mut world.sim, SETTLE_TICKS);

    let state = world.sim.npc_body_state(NPC).expect("the NPC body exists");
    assert!(
        state.placed && state.grounded,
        "placed {}, grounded {}",
        state.placed,
        state.grounded
    );
    assert!(
        (state.feet.y - LEGACY_TOP).abs() <= CONTACT,
        "the NPC's feet are at {}, the legacy top is {LEGACY_TOP}, the floor {FLOOR}",
        state.feet.y
    );
}

/// The ragdoll placement registered under its own far cell while the ground and the crate belong
/// to the home cell, which holds the physics centre: the crate is dynamic by its cell, the ragdoll
/// stays legacy by its own.
fn two_cell_world_with_a_legacy_ragdoll() -> Ragdoll {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("skeleton.col.json");
    std::fs::write(&path, serde_json::to_vec(&free_sidecar()).unwrap()).unwrap();
    let mut group = object_group(
        RAGDOLL_PATH,
        vec![placement(RAGDOLL_REF, LEGACY_AT)],
        true,
        Some(6.0),
    );
    group.ragdoll_sidecar = Some(path.to_str().unwrap().to_owned());
    let batch = CellColliderBatch {
        terrain: TerrainCollision::Absent,
        objects: vec![group],
        primitives: Vec::new(),
    };
    let legacy_shape = prop_box(RAGDOLL_PATH, Vec3::ZERO, LEGACY_HALF).shape;
    let baked = bake(&batch, &[(RAGDOLL_PATH, vec![legacy_shape])]);
    let ground = ground_batch();
    let ground_baked = bake(&ground, &[]);
    let mut sim = SimWorld::new(
        PlayerMovement::default(),
        EyeHeights::default(),
        WorldClock::fixture(),
    );
    sim.apply(SimCommand::AddCellColliders {
        grid: HOME_CELL,
        batch: Arc::new(ground),
        baked: Some(ground_baked),
    });
    sim.apply(SimCommand::AddCellColliders {
        grid: RAGDOLL_CELL,
        batch: Arc::new(batch),
        baked: Some(baked),
    });
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: HOME_CELL,
        radius: 1,
    });
    tick(&mut sim, 2);
    Ragdoll { sim, _dir: dir }
}

#[test]
fn a_dynamic_body_still_rests_on_a_ragdoll_legacy_collider() {
    let mut world = two_cell_world_with_a_legacy_ragdoll();
    assert_legacy_collider_present(&world.sim);
    let crate_at = Vec3::new(LEGACY_AT.x, LEGACY_TOP + CRATE_DROP_HEIGHT, LEGACY_AT.z);
    drop_crate(&mut world.sim, crate_at);

    tick(&mut world.sim, SETTLE_TICKS);

    let above = Vec3::new(LEGACY_AT.x, RAY_ORIGIN_HEIGHT, LEGACY_AT.z);
    let hit = world
        .sim
        .physics
        .ray_attribution(above, Vec3::NEG_Y, RAY_REACH)
        .expect("a ray from above meets the crate or the ground");
    let crate_top = RAY_ORIGIN_HEIGHT - hit.dist;
    assert!(
        hit.ref_id.as_deref() == Some("00000A:*dropped")
            && (crate_top - (LEGACY_TOP + 2.0 * CRATE_HALF_EXTENT)).abs() <= CONTACT,
        "the ray meets {:?} with its top at {crate_top}: the crate rests on the legacy top {LEGACY_TOP} \
         when that is {}, on the floor {FLOOR} when it is {}",
        hit.ref_id,
        LEGACY_TOP + 2.0 * CRATE_HALF_EXTENT,
        FLOOR + 2.0 * CRATE_HALF_EXTENT
    );
}

#[test]
fn a_walking_player_opens_a_hinged_leaf_and_passes_through() {
    use super::FIXED_DT;
    use super::player::RADIUS;
    use super::test_world::{hold, running};

    const PLANE_X: f32 = 200.0;
    const HALF_WIDTH: f32 = 6.0;
    const HALF_HEIGHT: f32 = 7.0;
    const HALF_THICKNESS: f32 = 0.5;
    const BOTTOM: f32 = 0.3;
    const START_DISTANCE: f32 = 15.0;
    const MARGIN_SECONDS: f32 = 2.0;
    let vertices: Vec<[f32; 3]> = [-HALF_THICKNESS, HALF_THICKNESS]
        .into_iter()
        .flat_map(|x| {
            [-HALF_HEIGHT, HALF_HEIGHT].into_iter().flat_map(move |y| {
                [-HALF_WIDTH, HALF_WIDTH]
                    .into_iter()
                    .map(move |z| [x, y, z])
            })
        })
        .collect();
    let axis_rotation = [
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let height = BOTTOM + HALF_HEIGHT;
    let sidecar = json!({
        "version": 2,
        "bodies": [
            {"node": "Anchor", "mass": 0.0, "anchor": true, "damping": [0.0, 0.0],
             "rest": {"t": [0.0, height, -HALF_WIDTH], "r": [0.0, 0.0, 0.0, 1.0]},
             "shapes": [], "node_parent": null},
            {"node": "Leaf", "mass": 2.0, "anchor": false, "damping": [0.1, 0.1],
             "rest": {"t": [0.0, height, 0.0], "r": [0.0, 0.0, 0.0, 1.0]},
             "shapes": [{"type": "convex", "vertices": vertices, "convex_radius": 0.0}],
             "node_parent": 0}
        ],
        "constraints": [{"type": "hinge", "parent": 0, "child": 1,
            "frame_parent": {"t": [0.0, 0.0, 0.0], "r": axis_rotation},
            "frame_child": {"t": [0.0, 0.0, -HALF_WIDTH], "r": axis_rotation}}]
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("leaf.col.json");
    std::fs::write(&path, serde_json::to_vec(&sidecar).unwrap()).unwrap();
    let leaf_at = Vec3::new(PLANE_X, 0.0, -100.0);
    let wall_half = Vec3::new(40.0, HALF_HEIGHT, HALF_WIDTH);
    let wall_a = prop_box(
        "meshes\\wall_a.glb",
        leaf_at + Vec3::new(0.0, HALF_HEIGHT, -2.0 * HALF_WIDTH),
        wall_half,
    );
    let wall_b = prop_box(
        "meshes\\wall_b.glb",
        leaf_at + Vec3::new(0.0, HALF_HEIGHT, 2.0 * HALF_WIDTH),
        wall_half,
    );
    let (mut batch, _) = super::test_world::cell_with_props(ground_batch(), &[wall_a, wall_b], 0);
    let mut group = object_group(
        RAGDOLL_PATH,
        vec![placement(RAGDOLL_REF, leaf_at)],
        true,
        Some(2.0),
    );
    group.ragdoll_sidecar = Some(path.to_str().unwrap().to_owned());
    batch.objects.push(group);
    let wall_shape = prop_box("wall", Vec3::ZERO, wall_half).shape;
    let legacy_shape = prop_box(
        RAGDOLL_PATH,
        Vec3::new(0.0, height, 0.0),
        Vec3::new(HALF_THICKNESS, HALF_HEIGHT, HALF_WIDTH),
    )
    .shape;
    let baked = bake(
        &batch,
        &[
            ("meshes\\wall_a.glb", vec![wall_shape.clone()]),
            ("meshes\\wall_b.glb", vec![wall_shape]),
            (RAGDOLL_PATH, vec![legacy_shape]),
        ],
    );
    let movement = PlayerMovement::default();
    let pace = movement.standing.run.forward;
    let mut sim = SimWorld::new(movement, EyeHeights::default(), WorldClock::fixture());
    sim.apply(SimCommand::AddCellColliders {
        grid: HOME_CELL,
        batch: Arc::new(batch),
        baked: Some(baked),
    });
    sim.apply(SimCommand::SetPhysicsCenter {
        grid: HOME_CELL,
        radius: 1,
    });
    tick(&mut sim, 2);
    let joint = sim
        .physics
        .world
        .impulse_joints
        .iter()
        .next()
        .expect("hinge exists")
        .1;
    let (anchor, leaf) = (joint.body1(), joint.body2());
    let anchor_start = *sim.physics.world.bodies[anchor].position();
    let leaf_start = *sim.physics.world.bodies[leaf].rotation();
    drop_player_above(
        &mut sim,
        leaf_at + Vec3::new(-START_DISTANCE, 0.0, HALF_WIDTH / 2.0),
        FLOOR,
    );
    hold(&mut sim, running(0.0));
    let ticks =
        ((START_DISTANCE + RADIUS) / pace / FIXED_DT + MARGIN_SECONDS / FIXED_DT).ceil() as u32;
    let mut max_turn = 0.0_f32;
    for _ in 0..ticks {
        tick(&mut sim, 1);
        let rotation = *sim.physics.world.bodies[leaf].rotation() * leaf_start.inverse();
        max_turn = max_turn.max(2.0 * rotation.y.abs().atan2(rotation.w.abs()));
    }
    let end = position(&sim);
    assert!(end.x > PLANE_X + RADIUS, "player ended at {end}");
    assert!(
        max_turn > (RADIUS / (2.0 * HALF_WIDTH)).asin(),
        "leaf turned {max_turn} radians"
    );
    assert_eq!(*sim.physics.world.bodies[anchor].position(), anchor_start);
}
