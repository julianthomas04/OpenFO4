//! The spouse cryo pod's `StagesCycle` graph checked against a converted installation: the
//! installer's index, the converted graph unit and the model's own sequences together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_object_graph -- --ignored --nocapture`.

use super::gltf_import::AnimationAsset;
use super::object_graph::{EventReply, ObjectGraphs};
use super::rig::AnimationRig;
use crate::assets::types::glb_key::glb_key;
use crate::assets::{AssetRootEnv, resolve_asset_root};

const POD_MODEL: &str = r"Furniture\CryoPod\CryoPod02.nif";
const START_STATE: &str = "stage1State";
const TRANSITION_STATE: &str = "stage2Transition";
const OPEN_STATE: &str = "stage2State";
const OPEN_EVENT: &str = "Stage2";
const DONE_EVENT: &str = "TransitionComplete";
/// `Stage2Transition` as the nif's sequence gives it, in seconds.
const OPENING_SECONDS: f32 = 5.3333;
const TOLERANCE_SECONDS: f32 = 0.1;
const TICK_SECONDS: f32 = 1.0 / 60.0;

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

#[test]
#[ignore = "needs the converted pod model, graph unit and behavior graph index in the install"]
fn real_install_object_graph_stage2_plays_the_opening_and_its_text_key_ends_it() {
    let root = asset_root();
    let model = glb_key(POD_MODEL);
    let asset = AnimationAsset::load(&format!("{root}/{}", model.replace('\\', "/")))
        .expect("the converted pod model");
    let rig = AnimationRig::new(asset).expect("the pod rig");
    let mut graph = ObjectGraphs::open(&root)
        .engage(&model, &rig, "pod")
        .expect("the index names StagesCycle for the pod and the unit converts");
    graph.tick(0.0).unwrap();
    assert_eq!(graph.state_path(), START_STATE);

    let reply = graph.send_event(OPEN_EVENT).unwrap();

    let EventReply::Accepted {
        time_left: Some(left),
    } = reply
    else {
        panic!("{OPEN_EVENT} was not accepted with a time left: {reply:?}");
    };
    assert!((left - OPENING_SECONDS).abs() < TOLERANCE_SECONDS, "{left}");
    assert_eq!(graph.state_path(), TRANSITION_STATE);
    graph.take_stream();
    let mut elapsed = 0.0;
    let mut stream = Vec::new();
    while !stream.iter().any(|name| name == DONE_EVENT) && elapsed < 2.0 * OPENING_SECONDS {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        stream.extend(graph.take_stream());
    }
    assert!(stream.iter().any(|name| name == DONE_EVENT), "{stream:?}");
    assert!(
        (elapsed - OPENING_SECONDS).abs() < TOLERANCE_SECONDS,
        "{elapsed}"
    );
    assert_eq!(graph.state_path(), OPEN_STATE);
}
