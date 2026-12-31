//! Fixtures for the tests of object graphs: the synthetic pod graph as converted files, and a rig
//! whose sequences it plays.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::model_index::ModelGraphIndex;
use crate::anim::behavior::tests::{pod, skeleton};
use crate::anim::clip::Clip;
use crate::anim::gltf_import::AnimationAsset;
use crate::anim::rig::AnimationRig;

pub(crate) const POD_PROJECT: &str = "genericbehaviors/stagescycle/stagescycle.hkx";
pub(crate) const POD_MODEL: &str = "furniture/cryopod/cryopod02.nif";
/// A project of the converted index that is not on the allow-list.
pub(crate) const UNLISTED_PROJECT: &str = "magic/idleonload.hkx";
/// A model path as a placed reference carries it.
pub(crate) const POD_MODEL_KEY: &str = r"meshes\Furniture\CryoPod\CryoPod02.glb";

/// A rig of the test skeleton whose sequences are clips.
pub(crate) fn rig_of(clips: Vec<Clip>) -> Arc<AnimationRig> {
    Arc::new(
        AnimationRig::new(AnimationAsset {
            skeleton: skeleton(),
            anim_joints: vec![],
            clips,
            skins: vec![],
            warnings: vec![],
        })
        .unwrap(),
    )
}

/// The rig of the pod model: the test skeleton and the sequences of the pod graph.
pub(crate) fn pod_rig() -> Arc<AnimationRig> {
    rig_of(pod::pod_sequences())
}

/// Writes the pod graph as the installer's converted unit below `asset_root`, in the casing the
/// archive gives the folders (the index is lower case).
pub(crate) fn write_pod_unit(asset_root: &Path) {
    let unit = asset_root.join("meshes/GenericBehaviors/StagesCycle");
    std::fs::create_dir_all(unit.join("Behaviors")).unwrap();
    std::fs::create_dir_all(unit.join("Characters")).unwrap();
    let (graph, root) = pod::pod_graph();
    let write = |relative: &str, document: serde_json::Value| {
        std::fs::write(unit.join(relative), document.to_string()).unwrap();
    };
    write(
        "StagesCycle.project.json",
        json!({
            "schema": 1, "file": "GenericBehaviors/StagesCycle/StagesCycle.hkx",
            "characters": [r"Characters\Character.hkx"], "behaviors": [r"Behaviors\Behavior.hkx"]
        }),
    );
    write(
        "Characters/Character.character.json",
        json!({
            "schema": 1, "file": r"Characters\Character.hkx", "name": "Character", "rig": null,
            "behavior": r"Behaviors\Behavior.hkx", "variables": [], "boneWeightArrays": [],
            "boneIndexArrays": [], "animations": []
        }),
    );
    write("Behaviors/Behavior.behavior.json", graph.json(root));
}

/// An index that names `projects` for the pod model.
pub(crate) fn pod_index(projects: &[&str]) -> ModelGraphIndex {
    ModelGraphIndex::from_models([(
        POD_MODEL.to_owned(),
        projects
            .iter()
            .map(|project| (*project).to_owned())
            .collect(),
    )])
    .unwrap()
}
