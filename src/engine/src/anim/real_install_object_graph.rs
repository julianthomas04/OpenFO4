//! The spouse cryo pod's `StagesCycle` graph checked against a converted installation: the
//! installer's index, the converted graph unit and the model's own sequences together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_object_graph -- --ignored --nocapture`.

use super::gltf_import::AnimationAsset;
use super::object_graph::model_index::ModelGraphIndex;
use super::object_graph::{EventReply, ObjectGraph, ObjectGraphs};
use super::rig::AnimationRig;
use crate::assets::types::glb_key::glb_key;
use crate::assets::{AssetRootEnv, resolve_asset_root};

const POD_MODEL: &str = r"Furniture\CryoPod\CryoPod02.nif";
const START_STATE: &str = "stage1State";
const OPENING_STATE: &str = "stage2Transition";
const OPEN_STATE: &str = "stage2State";
const CLOSING_STATE: &str = "stage1Transition";
const OPEN_EVENT: &str = "Stage2";
const CLOSE_EVENT: &str = "Stage1";
const DONE_EVENT: &str = "TransitionComplete";
const SEQUENCES: [&str; 4] = ["Stage1", "Stage2Transition", "Stage2", "Stage1Transition"];
/// `Stage2Transition` and `Stage1Transition` as the nif's sequences give them, in seconds.
const OPENING_SECONDS: f32 = 5.3333;
const CLOSING_SECONDS: f32 = 4.8333;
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

fn pod_rig(root: &str, model: &str) -> AnimationRig {
    let asset = AnimationAsset::load(&format!("{root}/{}", model.replace('\\', "/")))
        .expect("the converted pod model");
    AnimationRig::new(asset).expect("the pod rig")
}

/// Plays on until `TransitionComplete` came, and returns how many seconds that took and how many
/// times it was delivered; goes on a little longer to see whether it comes again.
fn play_to_the_end(graph: &mut ObjectGraph, expected_seconds: f32) -> (f32, usize) {
    let mut elapsed = 0.0;
    let mut deliveries = 0;
    let mut done_at = None;
    while elapsed < 2.0 * expected_seconds {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        let count = graph
            .take_stream()
            .iter()
            .filter(|name| *name == DONE_EVENT)
            .count();
        deliveries += count;
        if count > 0 && done_at.is_none() {
            done_at = Some(elapsed);
        }
    }
    (done_at.expect("TransitionComplete never came"), deliveries)
}

fn accepted_time_left(reply: &EventReply) -> f32 {
    match reply {
        EventReply::Accepted {
            time_left: Some(left),
        } => *left,
        other => panic!("not accepted with a time left: {other:?}"),
    }
}

#[test]
#[ignore = "needs the converted pod model, graph unit and behavior graph index in the install"]
fn real_install_object_graph_every_text_key_of_the_pod_sequences_lies_within_its_clip() {
    let root = asset_root();
    let rig = pod_rig(&root, &glb_key(POD_MODEL));

    for name in SEQUENCES {
        let clip = &rig.asset.clips[rig.clip_index(name).unwrap_or_else(|| panic!("{name}"))];
        for marker in clip.markers() {
            assert!(
                marker.time <= clip.duration(),
                "{name}: text key '{}' at {} s lies past the clip's end at {} s",
                marker.text,
                marker.time,
                clip.duration()
            );
        }
    }
}

#[test]
#[ignore = "needs the converted pod model, graph unit and behavior graph index in the install"]
fn real_install_object_graph_the_pod_opens_closes_and_opens_again_with_one_completion_each() {
    let root = asset_root();
    let model = glb_key(POD_MODEL);
    let rig = pod_rig(&root, &model);
    let project = ModelGraphIndex::load(&root)
        .expect("the behavior graph index")
        .engaged_project(&model)
        .expect("the index names an allow-listed graph for the pod")
        .to_owned();
    let mut graph = ObjectGraphs::new(&root)
        .engage(&project, &model, &rig, "pod")
        .expect("the unit converts");
    graph.tick(0.0).unwrap();
    assert_eq!(graph.state_path(), START_STATE);

    let left = accepted_time_left(&graph.send_event(OPEN_EVENT).unwrap());
    assert!((left - OPENING_SECONDS).abs() < TOLERANCE_SECONDS, "{left}");
    assert_eq!(graph.state_path(), OPENING_STATE);
    assert!(matches!(
        graph.send_event(OPEN_EVENT).unwrap(),
        EventReply::Ignored(_)
    ));
    graph.take_stream();
    let (opened_after, deliveries) = play_to_the_end(&mut graph, OPENING_SECONDS);
    assert!(
        (opened_after - OPENING_SECONDS).abs() < TOLERANCE_SECONDS,
        "{opened_after}"
    );
    assert_eq!(deliveries, 1);
    assert_eq!(graph.state_path(), OPEN_STATE);
    assert!(matches!(
        graph.send_event(OPEN_EVENT).unwrap(),
        EventReply::Ignored(_)
    ));

    let left = accepted_time_left(&graph.send_event(CLOSE_EVENT).unwrap());
    assert!((left - CLOSING_SECONDS).abs() < TOLERANCE_SECONDS, "{left}");
    assert_eq!(graph.state_path(), CLOSING_STATE);
    graph.take_stream();
    let (closed_after, deliveries) = play_to_the_end(&mut graph, CLOSING_SECONDS);
    assert!(
        (closed_after - CLOSING_SECONDS).abs() < TOLERANCE_SECONDS,
        "{closed_after}"
    );
    assert_eq!(deliveries, 1);
    assert_eq!(graph.state_path(), START_STATE);

    let left = accepted_time_left(&graph.send_event(OPEN_EVENT).unwrap());
    assert!((left - OPENING_SECONDS).abs() < TOLERANCE_SECONDS, "{left}");
}
