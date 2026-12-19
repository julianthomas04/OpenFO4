//! Every collision shape the player can touch on the Vault 111 elevator car, its exterior car and
//! the gear door (deck, catwalk bases, rails, gates) is carried by a kinematic body that a clip of
//! the model moves. Ignored by default (needs an installation).
//!
//! The shapes come through the loader the cells use (`load_collision_shapes`, which binds each
//! shape's node to its joint), and the body type follows the rule of `PhysicsContext`: a shape with
//! a joint on a placement with a reference key rides a kinematic body, anything else is fixed.

use std::collections::{BTreeMap, HashSet};

use super::real_install::{commonwealth_collision, installed_streamer, interior_collision};
use super::{WorkerShared, animation_rig_for, load_collision_shapes, ragdoll_sidecar_path};
use crate::anim::rig::AnimationRig;
use crate::anim::skeleton::JointIndex;
use crate::sim::bake::build_shapes;
use crate::sim::collision::CellColliderBatch;

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
const ELEVATOR: &str = "0244EB:Fallout4.esm";
const EXTERIOR_CAR: &str = "0244EC:Fallout4.esm";
const GEAR_DOOR: &str = "0330C3:Fallout4.esm";
/// The grid cell that holds the exterior car's position (-89290.8, 90724.9), 4096 units a cell.
const EXTERIOR_CAR_GRID: (i32, i32) = (-22, 22);
/// `L_STATIC` in the `collision_layers` table: the shaft tubes and the generator, which no clip
/// moves. Every other layer of these models (`L_ANIMSTATIC` 2, `L_TRANSPARENT_SMALL_ANIM` 28)
/// belongs to a part that animates.
const STATIC_LAYER: u64 = 1;
const NO_NODE: &str = "(no node)";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Body {
    Kinematic,
    Fixed,
    Dropped,
}

struct Row {
    node: String,
    layer: Option<u64>,
    shapes: usize,
    kept: usize,
    joint: Option<JointIndex>,
    driver: Option<String>,
    body: Body,
}

impl Row {
    fn is_animated_part(&self) -> bool {
        self.layer != Some(STATIC_LAYER)
    }

    fn follows_a_clip(&self) -> bool {
        self.body == Body::Kinematic
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_elevator_deck_gates_and_weight_follow_the_clips_on_kinematic_bodies() {
    let (batch, _) = interior_collision(VAULT_111_CRYO);
    assert_moving_parts_follow_clips("elevator", &batch, ELEVATOR);
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_exterior_car_deck_and_hatches_follow_the_clips_on_kinematic_bodies() {
    let (batch, _) = commonwealth_collision(&[EXTERIOR_CAR_GRID])
        .into_iter()
        .next()
        .flatten()
        .expect("the exterior car's cell has a collision batch");
    assert_moving_parts_follow_clips("exterior car", &batch, EXTERIOR_CAR);
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_gear_door_catwalks_rails_and_leaf_follow_the_clips_on_kinematic_bodies() {
    let (batch, _) = interior_collision(VAULT_111_CRYO);
    assert_moving_parts_follow_clips("gear door", &batch, GEAR_DOOR);
}

fn assert_moving_parts_follow_clips(label: &str, batch: &CellColliderBatch, ref_key: &str) {
    let streamer = installed_streamer();
    let shared = &streamer.worker_shared;
    let path = mesh_of_reference(batch, ref_key);
    let rows = rows_of(shared, path);
    print_table(label, ref_key, path, &rows);

    let failures: Vec<String> = rows
        .iter()
        .filter(|row| row.is_animated_part() && !row.follows_a_clip())
        .map(|row| {
            format!(
                "{} (layer {:?}, joint {:?}, {:?})",
                row.node, row.layer, row.joint, row.body
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{label} {ref_key} {path}: shapes of animated parts that no clip carries: {failures:#?}"
    );
    assert!(
        rows.iter().any(Row::follows_a_clip),
        "{label} {ref_key} {path}: nothing of the model moves"
    );
}

fn mesh_of_reference<'a>(batch: &'a CellColliderBatch, ref_key: &str) -> &'a str {
    batch
        .objects
        .iter()
        .find(|group| {
            group
                .placements
                .iter()
                .any(|placement| placement.ref_key.as_deref() == Some(ref_key))
        })
        .unwrap_or_else(|| panic!("the cell has no collision placement for {ref_key}"))
        .path
        .as_str()
}

fn rows_of(shared: &WorkerShared, path: &str) -> Vec<Row> {
    let parts = load_collision_shapes(shared, path);
    let rig = animation_rig_for(shared, path)
        .unwrap_or_else(|| panic!("{path} has no animation rig; its colliders would stay static"));
    let baked = build_shapes(&parts, 1.0, path);
    let driven = driven_by_clips(&rig);

    let mut raw: BTreeMap<(String, Option<u64>), usize> = BTreeMap::new();
    for (node, layer) in raw_shapes(shared, path) {
        *raw.entry((node, layer)).or_default() += 1;
    }
    raw.into_iter()
        .map(|((node, layer), shapes)| {
            let of_node: Vec<_> = parts
                .iter()
                .filter(|part| part.node.as_deref().unwrap_or(NO_NODE) == node)
                .collect();
            let joint = of_node.iter().find_map(|part| part.joint);
            let rides_a_body =
                joint.is_some_and(|joint| baked.iter().any(|cached| cached.joint == Some(joint)));
            let kept_solid = shared
                .player_layers
                .solidity(layer.and_then(|layer| u8::try_from(layer).ok()))
                .is_solid();
            let body = match (kept_solid, rides_a_body) {
                (false, _) => Body::Dropped,
                (true, true) => Body::Kinematic,
                (true, false) => Body::Fixed,
            };
            Row {
                node,
                layer,
                shapes,
                kept: of_node.len(),
                joint,
                driver: joint.and_then(|joint| driving_joint(&rig, &driven, joint)),
                body,
            }
        })
        .collect()
}

/// The node and layer of every shape of the model's sidecar, as the installer wrote them.
fn raw_shapes(shared: &WorkerShared, path: &str) -> Vec<(String, Option<u64>)> {
    let sidecar = ragdoll_sidecar_path(&shared.asset_root, path)
        .unwrap_or_else(|| panic!("{path} is no glb model"));
    let text =
        std::fs::read_to_string(&sidecar).unwrap_or_else(|error| panic!("{sidecar}: {error}"));
    let document: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{sidecar}: {error}"));
    document["shapes"]
        .as_array()
        .unwrap_or_else(|| panic!("{sidecar} has no shapes list"))
        .iter()
        .map(|shape| {
            (
                shape["node"].as_str().unwrap_or(NO_NODE).to_owned(),
                shape["layer"].as_u64(),
            )
        })
        .collect()
}

/// Joints a clip or the model's animation marking moves directly, not through an ancestor.
fn driven_by_clips(rig: &AnimationRig) -> HashSet<JointIndex> {
    let bound = (0..rig.asset.clips.len()).flat_map(|clip| rig.binding(clip).bound_joints());
    rig.asset.anim_joints.iter().copied().chain(bound).collect()
}

/// The nearest joint at or above `joint` that a clip moves directly.
fn driving_joint(
    rig: &AnimationRig,
    driven: &HashSet<JointIndex>,
    joint: JointIndex,
) -> Option<String> {
    let skeleton = &rig.asset.skeleton;
    let mut at = Some(joint);
    while let Some(current) = at {
        if driven.contains(&current) {
            return Some(skeleton.names()[usize::from(current)].clone());
        }
        at = skeleton.parents()[usize::from(current)];
    }
    None
}

fn print_table(label: &str, ref_key: &str, path: &str, rows: &[Row]) {
    println!("\n{label} {ref_key} {path}");
    println!(
        "{:<28} {:>5} {:>6} {:>5} {:>6} {:<18} {:<8} {:<10}",
        "shape node", "layer", "shapes", "kept", "joint", "animated by", "animated", "body"
    );
    for row in rows {
        println!(
            "{:<28} {:>5} {:>6} {:>5} {:>6} {:<18} {:<8} {:<10}",
            row.node,
            row.layer.map_or("-".to_owned(), |layer| layer.to_string()),
            row.shapes,
            row.kept,
            row.joint.map_or("-".to_owned(), |joint| joint.to_string()),
            row.driver.as_deref().unwrap_or("-"),
            if row.driver.is_some() { "yes" } else { "no" },
            format!("{:?}", row.body),
        );
    }
}
