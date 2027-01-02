//! Builders for sim-level tests. Everything is the real thing: a real rapier
//! world, the real shape bake and a real terrain heightfield; only the content is
//! synthetic and tiny.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Quat, Vec3};

use super::{ActivationMode, PhysicsContext, cast_scene_ray, scene_query_filter};
use crate::sim::bake::{BakedCellColliders, ShapeBakeCache};
use crate::sim::collision::{
    CellColliderBatch, ColShape, ObjectColliderGroup, PartLocal, PartShape, Placement,
    TerrainColliderSpec, TerrainCollision,
};
use crate::sim::mirror::KinematicMirror;
use crate::sim::{CellGrid, EntityId};

/// The cell holding the ground quad and, in most tests, the objects.
pub const GROUND_CELL: CellGrid = (0, 0);
/// Cell below `GROUND_CELL` on the grid's Y axis (engine -Z), for objects that must outlive the ground cell.
pub const NEIGHBOUR_CELL: CellGrid = (0, 1);

/// The terrain of one cell, flat at height 0: it fills whichever cell the batch is added to.
pub fn ground_batch() -> CellColliderBatch {
    CellColliderBatch {
        terrain: TerrainCollision::Present(TerrainColliderSpec::flat(0.0)),
        objects: vec![],
        primitives: Vec::new(),
    }
}

/// The terrain heights of a batch built by [`ground_batch`], for tests that corrupt them.
pub fn terrain_mut(batch: &mut CellColliderBatch) -> &mut TerrainColliderSpec {
    match &mut batch.terrain {
        TerrainCollision::Present(spec) => spec,
        TerrainCollision::Absent | TerrainCollision::Failed => panic!("batch has no terrain"),
    }
}

pub fn placement(ref_key: &str, at: Vec3) -> Placement {
    Placement {
        translation: at,
        rotation: Quat::IDENTITY,
        scale: 1.0,
        ref_key: Some(ref_key.to_owned()),
        ragdoll_pose: None,
        part_local: None,
    }
}

/// A part of the weapon REFR `ref_key` at `at`, offset by `local` inside it.
pub fn part_placement(ref_key: &str, at: Vec3, local: Vec3) -> Placement {
    Placement {
        part_local: Some(PartLocal {
            translation: local,
            rotation: Quat::IDENTITY,
        }),
        ..placement(ref_key, at)
    }
}

/// A part of the weapon REFR `ref_key` at `at`, posed by `local` inside it.
pub fn part_placement_posed(ref_key: &str, at: Vec3, local: PartLocal) -> Placement {
    Placement {
        part_local: Some(local),
        ..placement(ref_key, at)
    }
}

pub fn box_shape(half_extent: f32) -> PartShape {
    box_shape_posed(half_extent, Vec3::ZERO, Quat::IDENTITY)
}

/// A box whose own pose inside its mesh is `center` and `rotation`.
pub fn box_shape_posed(half_extent: f32, center: Vec3, rotation: Quat) -> PartShape {
    PartShape {
        shape: ColShape::Box {
            center,
            rotation,
            half_extents: Vec3::splat(half_extent),
        },
        node: None,
        joint: None,
        material: 0,
    }
}

pub fn object_group(
    path: &str,
    placements: Vec<Placement>,
    dynamic: bool,
    mass: Option<f32>,
) -> ObjectColliderGroup {
    ObjectColliderGroup {
        path: path.to_owned(),
        placements,
        dynamic,
        mass,
        ragdoll_sidecar: None,
        water: None,
        pinned: false,
    }
}

/// A static group whose placements become pinned bodies.
pub fn pinned_group(path: &str, placements: Vec<Placement>) -> ObjectColliderGroup {
    ObjectColliderGroup {
        pinned: true,
        ..object_group(path, placements, false, None)
    }
}

/// Bakes `batch` through the real worker path; `shapes` answers the lazy shape loader by mesh path.
pub fn bake(batch: &CellColliderBatch, shapes: &[(&str, Vec<PartShape>)]) -> BakedCellColliders {
    let cache_dir = tempfile::tempdir().unwrap();
    ShapeBakeCache::new(cache_dir.path().to_owned()).bake_cell(
        &batch.objects,
        |path| {
            let found = shapes.iter().find(|(known, _)| *known == path);
            Arc::new(found.map_or_default(|(_, parts)| parts.clone()))
        },
        |_| None,
        |_| None,
    )
}

/// A context in which activated bodies are simulated at once, as `OPENFO4_PHYSICS_ACTIVATION=wake`.
pub fn wake_context() -> PhysicsContext {
    let mut context = PhysicsContext::new();
    context.activation = ActivationMode::Wake;
    context
}

/// Runs fixed ticks the way `SimWorld::tick` does: the pipeline only steps when something needs it.
pub fn run_ticks(context: &mut PhysicsContext, ticks: u32) {
    for _ in 0..ticks {
        if context.needs_step() {
            context.step();
        }
    }
}

/// A minimal valid `.col.json` body.
pub const SIDECAR: &[u8] = br#"{"shapes":[{"type":"sphere","radius":1.0}]}"#;

/// Writes `contents` to `dir/name` and returns the path.
pub fn write_file(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, contents).unwrap();
    path
}

/// A real `.col.json` file in its own directory, standing in for the installer's output.
pub fn sidecar_file(contents: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = write_file(dir.path(), "crate.col.json", contents);
    (dir, path)
}

/// Sets the file's modification time to `seconds` after the Unix epoch.
pub fn set_mtime(path: &Path, seconds: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
        .unwrap();
}

/// What a test reads back from one dynamic body.
pub struct BodyProbe {
    pub translation: Vec3,
    pub rotation: Quat,
    pub linvel: Vec3,
    pub angvel: Vec3,
    pub sleeping: bool,
    pub dynamic: bool,
}

/// Where the player's mirror aims for the next step; `None` before the player has one.
pub fn player_mirror_target(context: &PhysicsContext) -> Option<Vec3> {
    context.player_mirror.as_ref().map(KinematicMirror::target)
}

/// The pose of the one kinematic body that is not the player's mirror: the animated part a test
/// placed and drove through `set_kinematic_poses`.
pub fn animated_body_pose(context: &PhysicsContext) -> (Vec3, Quat) {
    let mirror = context.player_mirror.as_ref().map(KinematicMirror::body);
    let mut animated = context
        .world
        .bodies
        .iter()
        .filter(|(handle, body)| body.is_kinematic() && Some(*handle) != mirror);
    let (_, body) = animated.next().expect("an animated kinematic body exists");
    assert!(animated.next().is_none(), "exactly one animated body");
    (body.translation(), *body.rotation())
}

/// What the spawn's downward scene ray from `origin` meets, against the kinematic body of one
/// joint of a placed reference.
#[derive(Debug, PartialEq)]
pub enum JointRay {
    NoJointBody,
    Miss,
    Hit { on_joint: bool, height: f32 },
}

pub fn downward_ray_against_joint(
    context: &PhysicsContext,
    origin: Vec3,
    entity: EntityId,
    joint: u16,
) -> JointRay {
    let Some(body) = context.kinematic.body_for(entity, joint) else {
        return JointRay::NoJointBody;
    };
    let Some((handle, distance)) = cast_scene_ray(
        &context.world,
        origin,
        -Vec3::Y,
        super::super::player::SPAWN_RAY_MAX,
        scene_query_filter(),
    ) else {
        return JointRay::Miss;
    };
    JointRay::Hit {
        on_joint: context.world.colliders[handle].parent() == Some(body),
        height: origin.y - distance,
    }
}

/// The current state of the dynamic body of `entity`.
pub fn body_probe(context: &PhysicsContext, entity: EntityId) -> BodyProbe {
    let body = &context.world.bodies[context.dyn_bodies[&entity].handle];
    BodyProbe {
        translation: body.translation(),
        rotation: *body.rotation(),
        linvel: body.linvel(),
        angvel: body.angvel(),
        sleeping: body.is_sleeping(),
        dynamic: body.is_dynamic(),
    }
}
