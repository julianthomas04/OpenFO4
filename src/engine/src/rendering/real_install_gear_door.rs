//! The Vault 111 gear door run by its behavior graph against a converted installation: the
//! kinematic bodies its collision shapes follow move with the leaf and the walkways. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_the_gear_door -- --ignored`.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use super::animated_objects::{
    ActivatorKind, AnimatedObjectEvent, AnimatedObjects, AnimatedRefr, GraphReply,
};
use crate::anim::gltf_import::AnimationAsset;
use crate::anim::object_graph::ObjectGraphs;
use crate::anim::object_graph::model_index::ModelGraphIndex;
use crate::anim::pose::local_to_model;
use crate::anim::rig::AnimationRig;
use crate::anim::sampler::{ClipCursors, sample};
use crate::anim::test_converted::ConvertedClip;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::sim::{EntityId, KinematicPose, refr_entity_id};

const DOOR: &str = "0330C3:Fallout4.esm";
const DOOR_MODEL: &str = r"Interiors\Vault\Doors\VltGearDoor\VltGearDoor01.nif";
const LEAF: &str = "GearDoor";
const WALKWAYS: [&str; 2] = ["c_WalkWay01Base", "c_WalkWay03Base"];
const TICK_SECONDS: f32 = 1.0 / 60.0;
/// How long after the leaf's last moving key, and after the `stage3` key, the run looks.
const AFTER_THE_LEAF_SECONDS: f32 = 10.0 * TICK_SECONDS;
const AFTER_THE_STAGE_KEY_SECONDS: f32 = 4.0 * TICK_SECONDS;
const RUN_SECONDS: f32 = 46.0;
/// The two lengths below are in engine units (1 engine unit = 10 game units) and the angle in
/// degrees: the door is placed at the origin without rotation or scale, so a body pose is in model
/// space.
const MOVED_UNITS: f32 = 1.0;
const MOVED_DEGREES: f32 = 1.0;
const SNAP_UNITS: f32 = 0.01;
/// The leaf stands at the end of its clip to within a rounding step of the body pose, in the same units.
pub(crate) const END_POSE_UNITS: f32 = 1e-3;
const END_POSE_ROTATION_COMPONENT: f32 = 1e-4;
const LEAF_CLIP: &str = "Stage2";

fn asset_root() -> String {
    resolve_asset_root(
        &AssetRootEnv::from_process(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation")
    .to_str()
    .expect("UTF-8 install path")
    .to_owned()
}

fn door_file(root: &str) -> String {
    format!(
        "{root}/meshes/{}",
        DOOR_MODEL.replace('\\', "/").replace(".nif", ".glb")
    )
}

/// The times after `Stage2` the run is held against, taken from the converted clip.
struct Expected {
    leaf_moved: f32,
    walkways_moved: f32,
    klaxon_stop: f32,
}

impl Expected {
    fn of_the_converted_clip(root: &str) -> Self {
        let clip = ConvertedClip::read(door_file(root), LEAF_CLIP);
        Self {
            leaf_moved: clip.settled_at(LEAF, END_POSE_ROTATION_COMPONENT) + AFTER_THE_LEAF_SECONDS,
            walkways_moved: clip.marker_time("stage3") + AFTER_THE_STAGE_KEY_SECONDS,
            klaxon_stop: clip.marker_time("KlaxonStop"),
        }
    }
}

/// The gear door placed as `0330C3`, engaged to the graph the index names for its model.
fn placed_door(root: &str) -> (AnimatedObjects, Arc<AnimationRig>) {
    let path = door_file(root);
    let asset = AnimationAsset::load(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let rig = Arc::new(AnimationRig::new(asset).expect("the door rig"));
    let project = ModelGraphIndex::load(root)
        .expect("the behavior graph index")
        .engaged_project(DOOR_MODEL)
        .expect("the gear door's graph is allowed")
        .to_owned();
    let mut objects = AnimatedObjects::with_graphs(ObjectGraphs::new(root));
    objects.apply_events(vec![AnimatedObjectEvent::Added(AnimatedRefr {
        entity: refr_entity_id(DOOR),
        model_path: DOOR_MODEL.to_owned(),
        form_key: DOOR.to_owned(),
        world: Mat4::IDENTITY,
        rig: Arc::clone(&rig),
        activatable: true,
        kind: ActivatorKind::Other,
        graph_project: Some(project),
    })]);
    (objects, rig)
}

/// The joint a collision shape on `node` follows, as cell assembly binds it: the node's joint
/// when a clip can move it.
fn moving_joint(rig: &AnimationRig, node: &str) -> u16 {
    let joint = rig
        .joint_by_name(node)
        .unwrap_or_else(|| panic!("the door model has no node {node}"));
    assert!(rig.is_moving(joint), "{node} is not moved by any clip");
    joint
}

/// The body's pose this frame; `None` when the object did not advance, so its bodies stay where
/// they were.
fn body_of(objects: &AnimatedObjects, entity: EntityId, joint: u16) -> Option<KinematicPose> {
    objects
        .kinematic_poses()
        .iter()
        .find(|pose| pose.entity == entity && pose.joint == joint)
        .copied()
}

/// Where the body that follows `joint` stands when `clip` has played to its end, as cell assembly
/// derives it from the pose: the joint's offset from its rest place, the door being placed
/// without rotation or scale.
fn body_at_the_end_of(rig: &AnimationRig, clip: &str, joint: u16) -> (Vec3, Quat) {
    let index = rig
        .clip_index(clip)
        .unwrap_or_else(|| panic!("the door model has no clip {clip}"));
    let clip = &rig.asset.clips[index];
    let mut local = rig.rest_local().to_vec();
    sample(
        clip,
        rig.binding(index),
        &mut ClipCursors::new(clip),
        clip.duration(),
        &mut local,
    )
    .expect("the clip samples");
    let mut model = vec![Mat4::IDENTITY; local.len()];
    local_to_model(&rig.asset.skeleton, &local, &mut model).expect("the pose matches the skeleton");
    let delta = model[usize::from(joint)] * rig.rest_model_inverse()[usize::from(joint)];
    let (_, rotation, translation) = delta.to_scale_rotation_translation();
    (translation, rotation)
}

fn moved(from: Option<KinematicPose>, to: Option<KinematicPose>) -> bool {
    let (Some(from), Some(to)) = (from, to) else {
        panic!("a body without a pose: {from:?} {to:?}")
    };
    from.translation.distance(to.translation) > MOVED_UNITS
        || from.rotation.angle_between(to.rotation).to_degrees() > MOVED_DEGREES
}

/// One frame of the run: seconds since `Stage2`, the graph's state and the bodies followed.
struct Frame {
    seconds: f32,
    state: String,
    leaf: Option<KinematicPose>,
    walkways: [Option<KinematicPose>; 2],
}

#[test]
#[ignore = "needs the converted gear door model, its collision sidecar, its graph unit and the index"]
fn real_install_the_gear_door_graph_moves_the_leaf_and_walkway_bodies() {
    let root = asset_root();
    let expected = Expected::of_the_converted_clip(&root);
    let (mut objects, rig) = placed_door(&root);
    let entity = refr_entity_id(DOOR);
    let leaf_joint = moving_joint(&rig, LEAF);
    let walkway_joints = WALKWAYS.map(|node| moving_joint(&rig, node));
    let frame = |objects: &AnimatedObjects, seconds: f32| Frame {
        seconds,
        state: objects
            .graph_state_path(entity)
            .expect("the door runs its graph"),
        leaf: body_of(objects, entity, leaf_joint),
        walkways: walkway_joints.map(|joint| body_of(objects, entity, joint)),
    };
    objects.tick(0.0);
    objects.take_markers();

    let reply = objects.send_event(entity, "Stage2");

    assert!(matches!(reply, GraphReply::Accepted { .. }), "{reply:?}");
    let mut frames = Vec::new();
    let mut klaxon_stops = Vec::new();
    let mut seconds = 0.0;
    while seconds < RUN_SECONDS {
        objects.tick(TICK_SECONDS);
        seconds += TICK_SECONDS;
        if objects
            .take_markers()
            .iter()
            .any(|marker| marker.name == "KlaxonStop")
        {
            klaxon_stops.push(seconds);
        }
        frames.push(frame(&objects, seconds));
    }
    let at = |wanted: f32| {
        frames
            .iter()
            .find(|frame| frame.seconds >= wanted)
            .expect("the run lasts that long")
    };

    let start = &frames[0];
    assert!(
        moved(start.leaf, at(expected.leaf_moved).leaf),
        "the leaf did not move in time"
    );
    for (index, node) in WALKWAYS.iter().enumerate() {
        assert!(
            moved(
                start.walkways[index],
                at(expected.walkways_moved).walkways[index]
            ),
            "{node} did not move in time"
        );
    }
    let (end_translation, end_rotation) = body_at_the_end_of(&rig, LEAF_CLIP, leaf_joint);
    // A settled object leaves the active set (`AnimatedObjects::tick`, `animated_objects.rs`) and
    // `kinematic_poses` is empty for it from then on; its bodies stay where the last frame put
    // them. The last frame with a pose is therefore where the leaf rests.
    let final_leaf = frames.iter().rev().find_map(|frame| frame.leaf);
    let leaf_poses = [
        ("at the leaf-moved time", at(expected.leaf_moved).leaf),
        (
            "when the walkways are done",
            at(expected.walkways_moved).leaf,
        ),
        ("in its last frame with a pose", final_leaf),
    ];
    for (when, leaf) in leaf_poses {
        let Some(leaf) = leaf else {
            panic!("the leaf has no pose {when}")
        };
        let same_rotation = if leaf.rotation.dot(end_rotation) < 0.0 {
            -end_rotation
        } else {
            end_rotation
        };
        let units = leaf.translation.distance(end_translation);
        assert!(
            units <= END_POSE_UNITS
                && leaf
                    .rotation
                    .abs_diff_eq(same_rotation, END_POSE_ROTATION_COMPONENT),
            "the leaf {when} is {units} engine units off the end of {LEAF_CLIP} or turned differently: {:?} against {end_rotation:?}",
            leaf.rotation
        );
    }
    assert_eq!(at(expected.walkways_moved).state, "stage3State");
    let last_stage2 = frames
        .iter()
        .rposition(|frame| frame.state == "stage2State")
        .expect("the door plays stage2State");
    let (before, after) = (&frames[last_stage2], &frames[last_stage2 + 1]);
    for (index, node) in WALKWAYS.iter().enumerate() {
        let (Some(last), Some(first)) = (before.walkways[index], after.walkways[index]) else {
            panic!("{node} has no pose across the transition")
        };
        let snap = last.translation.distance(first.translation);
        assert!(
            snap < SNAP_UNITS,
            "{node} jumps {snap} engine units from {} ({} s) to {} ({} s)",
            before.state,
            before.seconds,
            after.state,
            after.seconds
        );
    }
    let [klaxon_stop] = klaxon_stops.as_slice() else {
        panic!("KlaxonStop once: {klaxon_stops:?}")
    };
    assert!(
        (klaxon_stop - expected.klaxon_stop).abs() <= TICK_SECONDS + 1e-3,
        "KlaxonStop at {klaxon_stop} s"
    );
}
