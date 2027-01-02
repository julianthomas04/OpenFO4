//! Placed objects' behavior graphs checked against a converted installation: the installer's
//! index, the converted graph units and the models' own sequences together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_object_graph -- --ignored --nocapture`.

use super::behavior::Issue;
use super::behavior::format::BehaviorFile;
use super::gltf_import::AnimationAsset;
use super::object_graph::model_index::ModelGraphIndex;
use super::object_graph::{EventReply, IgnoredEvent, ObjectGraph, ObjectGraphs};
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
/// The pod's invisible collision plug, which only the open and the close key. Every length about
/// it below is in engine units (1 engine unit = 10 game units), with Y up: a game position
/// (x, y, z) is (0.1x, 0.1z, -0.1y) (`src/installer/file_converters/game_coordinates.cs:21`,
/// keys: `nif_controller_extractor.cs:176`).
const PUSHER: &str = "ColPush01";
/// The least rise along Y that counts the plug as lifted by the open keyed in the converted clip.
const PUSHER_OUT_MIN: f32 = 50.0;
/// How far, in engine units, the held plug may be from the last pose of the open; a hold one
/// frame late is off by about 0.05.
const PUSHER_HOLD_TOLERANCE: f32 = 1e-3;
/// How long into the open state the pusher is followed: past the graph's 0.5 s blend.
const HELD_CHECK_SECONDS: f32 = 1.0;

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

/// The pod's graph as the index engages it for `model`, at its start state.
fn engaged_pod(root: &str, model: &str, rig: &AnimationRig) -> ObjectGraph {
    let project = ModelGraphIndex::load(root)
        .expect("the behavior graph index")
        .engaged_project(model)
        .expect("the index names an allow-listed graph for the pod")
        .to_owned();
    ObjectGraphs::new(root)
        .engage(&project, model, rig, "pod")
        .expect("the unit converts")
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

const STAGES_CYCLE_PROJECT: &str = "genericbehaviors/stagescycle/stagescycle.hkx";
const PICKUP_PROJECT: &str = "animobjects/npcpipboygroundtake01/npcpipboygroundtake01.hkx";
const PICKUP_MODEL: &str = "animobjects/npcpipboygroundtake01/npcpipboygroundtake01.nif";
const ELEVATOR_PROJECT: &str = "interiors/vault/rooms/vltelevator/vltelevator.hkx";
const INTERIOR_ELEVATOR: &str = "interiors/vault/rooms/vltelevator/vltelevator.nif";
const EXTERIOR_ELEVATOR: &str = "interiors/vault/rooms/vltelevator/vltelevatorexterior.nif";

/// A model the index engages a graph for, at the graph's start state.
struct EngagedModel {
    model: String,
    rig: AnimationRig,
    graph: ObjectGraph,
}

impl EngagedModel {
    /// The sequences the graph names that the model has no clip for, sorted, each once.
    fn unresolved_sequences(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .graph
            .instance()
            .clip_report()
            .entries()
            .iter()
            .filter_map(|entry| match &entry.issue {
                Issue::UnresolvedClip { animation } => Some(animation.clone()),
                _ => None,
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    fn duration_of(&self, clip: &str) -> f32 {
        let index = self
            .rig
            .clip_index(clip)
            .unwrap_or_else(|| panic!("{}: no clip {clip}", self.model));
        self.rig.asset.clips[index].duration()
    }
}

/// `model` engaged with the graph of `project` and posed once at its start state; `None` for a
/// model without clips, which never animates.
fn engage_model(
    graphs: &mut ObjectGraphs,
    root: &str,
    project: &str,
    model: &str,
) -> Option<EngagedModel> {
    let path = format!("{root}/meshes/{}", model.replace(".nif", ".glb"));
    let asset = AnimationAsset::load(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    if asset.clips.is_empty() {
        return None;
    }
    let rig = AnimationRig::new(asset).unwrap_or_else(|error| panic!("{model}: {error}"));
    let mut graph = graphs
        .engage(project, model, &rig, model)
        .unwrap_or_else(|error| panic!("{model}: {error}"));
    graph.tick(0.0).unwrap();
    assert_eq!(graph.pose().len(), rig.asset.skeleton.len(), "{model}");
    assert!(
        graph.pose().iter().all(|trs| trs.translation.is_finite()
            && trs.rotation.is_finite()
            && trs.scale.is_finite()),
        "{model}: a pose that is not finite"
    );
    Some(EngagedModel {
        model: model.to_owned(),
        rig,
        graph,
    })
}

/// Every model the install's index engages `project` for: the ones with clips engaged and posed
/// once at their start state, and the index keys of the ones without clips, which never animate.
fn engage_every_model(root: &str, project: &str) -> (Vec<EngagedModel>, Vec<String>) {
    let index = ModelGraphIndex::load(root).expect("the behavior graph index");
    let mut graphs = ObjectGraphs::new(root);
    let mut engaged = Vec::new();
    let mut without_clips = Vec::new();
    for model in index.models_engaging(project) {
        match engage_model(&mut graphs, root, project, model) {
            Some(engaged_model) => engaged.push(engaged_model),
            None => without_clips.push(model.to_owned()),
        }
    }
    (engaged, without_clips)
}

/// Ticks at 60 frames a second until `name` reaches the stream, at most `limit` seconds; when it
/// came, counted from the call.
fn seconds_until(graph: &mut ObjectGraph, name: &str, limit: f32) -> Option<f32> {
    let mut elapsed = 0.0;
    while elapsed < limit {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        if graph.take_stream().iter().any(|raised| raised == name) {
            return Some(elapsed);
        }
    }
    None
}

#[test]
#[ignore = "needs the converted pickup furniture, its graph unit and the behavior graph index"]
fn real_install_object_graph_the_pickup_furniture_plays_its_take_and_rests_in_the_second_idle() {
    let root = asset_root();
    let (mut engaged, without_clips) = engage_every_model(&root, PICKUP_PROJECT);

    assert_eq!(without_clips, Vec::<String>::new());
    let [pickup] = engaged.as_mut_slice() else {
        panic!("one model engages the pickup graph")
    };
    assert_eq!(pickup.model, PICKUP_MODEL);
    assert_eq!(pickup.unresolved_sequences(), Vec::<String>::new());
    assert_eq!(pickup.graph.state_path(), "AnimIdle01");
    pickup.graph.take_stream();

    let reply = pickup.graph.send_event("Off").unwrap();

    let take = pickup.duration_of("AnimPlay01");
    assert!(
        matches!(reply, EventReply::Accepted { time_left: Some(left) } if (left - take).abs() < 1e-3),
        "{reply:?}"
    );
    assert_eq!(pickup.graph.state_path(), "AnimPlay01");
    let ended = seconds_until(&mut pickup.graph, "End", 2.0 * take)
        .expect("the take's last text key 'end' raises the graph event End");
    assert!(
        (ended - take).abs() <= TICK_SECONDS + 1e-3,
        "End after {ended} s, the take is {take} s"
    );
    assert_eq!(pickup.graph.state_path(), "AnimIdle02");
}

#[test]
#[ignore = "needs the converted pickup furniture, its graph unit and the behavior graph index"]
fn real_install_object_graph_the_pickup_graph_has_the_off_event_that_the_annotation_filter_looks_up()
 {
    let root = asset_root();
    let (engaged, _) = engage_every_model(&root, PICKUP_PROJECT);

    let [pickup] = engaged.as_slice() else {
        panic!("one model engages the pickup graph")
    };

    assert!(pickup.graph.has_event("Off"));
    assert!(pickup.graph.has_event("off"), "ASCII case does not matter");
    assert!(!pickup.graph.has_event("NoSuchEventOfThePickupGraph"));
}

const PLAYER_POD_PROJECT: &str = "furniture/cryopod/cryopod01.hkx";
const PLAYER_POD_MODEL: &str = "furniture/cryopod/cryopod01.nif";
const POD_SCENE_MARKER_MODEL: &str = "markers/markercryopodscene.nif";

/// The player pod with the graph the allow-list engages for it. The scene marker the index names
/// the same graph for has no clips, so the pod is the only model that animates.
fn engage_the_player_pod(root: &str) -> EngagedModel {
    let (engaged, without_clips) = engage_every_model(root, PLAYER_POD_PROJECT);
    assert_eq!(
        without_clips,
        [POD_SCENE_MARKER_MODEL],
        "the scene marker never animates"
    );
    let Ok([pod]) = <[EngagedModel; 1]>::try_from(engaged) else {
        panic!("only the player's pod engages its graph")
    };
    assert_eq!(pod.model, PLAYER_POD_MODEL);
    pod
}

fn send_accepted(graph: &mut ObjectGraph, event: &str) {
    let reply = graph.send_event(event).unwrap();
    assert!(
        matches!(reply, EventReply::Accepted { .. }),
        "{event}: {reply:?}"
    );
}

#[test]
#[ignore = "needs the converted elevator models, graph unit and behavior graph index"]
fn real_install_object_graph_elevator_stage_chain_follows_each_models_keys() {
    let root = asset_root();
    let (mut cars, _) = engage_every_model(&root, ELEVATOR_PROJECT);
    assert_eq!(cars.len(), 2);
    for car in &mut cars {
        assert!(car.model == INTERIOR_ELEVATOR || car.model == EXTERIOR_ELEVATOR);
        send_accepted(&mut car.graph, "stage2");
        assert_eq!(car.graph.state_path(), "stage2State");
        let descent = car.duration_of("stage2");
        if car.model == INTERIOR_ELEVATOR {
            let elapsed = seconds_until(&mut car.graph, "Stage2Idle", descent + 1.0)
                .expect("interior stage2 raises Stage2Idle");
            assert!((elapsed - descent).abs() <= TICK_SECONDS + 1e-3);
            assert_eq!(car.graph.state_path(), "Stage2Idle");
        } else {
            assert!(seconds_until(&mut car.graph, "Stage2Idle", descent + 0.1).is_none());
            assert_eq!(car.graph.state_path(), "stage2State");
        }
        send_accepted(&mut car.graph, "stage3");
        assert_eq!(car.graph.state_path(), "stage3State");
        let ascent = car.duration_of("stage3");
        car.graph.tick(ascent).unwrap();
        assert_eq!(car.graph.state_path(), "stage3State");
        send_accepted(&mut car.graph, "stage4");
        let rise = car.duration_of("stage4");
        car.graph.take_stream();
        let elapsed =
            seconds_until(&mut car.graph, "stage5", rise + 1.0).expect("stage4 raises stage5");
        assert!(
            (elapsed - rise).abs() <= TICK_SECONDS + 1e-3,
            "{elapsed} {rise}"
        );
        assert_eq!(car.graph.state_path(), "stage5State");
        send_accepted(&mut car.graph, "stage7");
        car.graph.tick(0.5).unwrap();
        assert_eq!(car.graph.state_path(), "stage7State");
        send_accepted(&mut car.graph, "stage8");
        assert_eq!(car.graph.state_path(), "stage8Stage");
    }
}

#[test]
#[ignore = "needs the converted elevator models, graph unit and behavior graph index"]
fn real_install_object_graph_elevator_stage8_raises_fade_and_collision_at_their_keys() {
    let root = asset_root();
    let (mut cars, _) = engage_every_model(&root, ELEVATOR_PROJECT);
    assert_eq!(cars.len(), 2);
    for car in &mut cars {
        let clip = &car.rig.asset.clips[car.rig.clip_index("stage8").unwrap()];
        let key_time = |name: &str| {
            clip.markers()
                .iter()
                .find(|marker| marker.text == name)
                .unwrap_or_else(|| panic!("{}: missing {name}", car.model))
                .time
        };
        let fade = key_time("FadeToBlack");
        let collision = key_time("ToggleCollision");
        assert!((fade - 7.533_325).abs() < 1e-4);
        assert!((collision - 10.333_328).abs() < 1e-4);
        send_accepted(&mut car.graph, "stage7");
        car.graph.tick(0.5).unwrap();
        send_accepted(&mut car.graph, "stage8");
        car.graph.take_stream();
        let fade_at = seconds_until(&mut car.graph, "FadeToBlack", fade + 1.0).unwrap();
        let collision_after = seconds_until(&mut car.graph, "ToggleCollision", collision).unwrap();
        assert!((fade_at - fade).abs() <= TICK_SECONDS + 1e-3);
        assert!((fade_at + collision_after - collision).abs() <= TICK_SECONDS + 1e-3);
    }
}

/// `g_idleSitInstant` seats the pod; `standStart` stands it up, after which
/// the pod plays `GameStartCryo`, whose key `Ready` opens it with `ExitCryo`, whose key
/// `exitStop` leaves it in `UnoccupiedCryo`.
#[test]
#[ignore = "needs the converted player pod, its graph unit and the behavior graph index"]
fn real_install_object_graph_the_player_pod_wakes_up_and_raises_exit_stop_after_both_clips() {
    let root = asset_root();
    let mut pod = engage_the_player_pod(&root);

    assert_eq!(pod.unresolved_sequences(), Vec::<String>::new());
    assert_eq!(pod.graph.state_path(), "UnoccupiedIdle");

    send_accepted(&mut pod.graph, "g_idleSitInstant");
    assert_eq!(pod.graph.state_path(), "GameStartOccupied");
    pod.graph.tick(1.0).unwrap();
    pod.graph.take_stream();
    send_accepted(&mut pod.graph, "standStart");
    assert_eq!(pod.graph.state_path(), "GameStart");

    let wake = pod.duration_of("GameStartCryo");
    let open = pod.duration_of("ExitCryo");
    let ready = seconds_until(&mut pod.graph, "Ready", 2.0 * wake).expect("Ready");
    assert!(
        (ready - wake).abs() <= TICK_SECONDS + 1e-3,
        "Ready after {ready} s"
    );
    assert_eq!(pod.graph.state_path(), "ExitCryo");
    let stopped = seconds_until(&mut pod.graph, "exitStop", 2.0 * open).expect("exitStop");
    assert!(
        (ready + stopped - (wake + open)).abs() <= 2.0 * TICK_SECONDS + 1e-3,
        "exitStop {} s after standStart, the clips last {} s",
        ready + stopped,
        wake + open
    );
    assert_eq!(pod.graph.state_path(), "UnoccupiedCryo");
}

fn dropped_payloads(engaged: &EngagedModel) -> Vec<(String, usize, String)> {
    engaged
        .graph
        .instance()
        .behavior()
        .dropped_payloads()
        .iter()
        .map(|dropped| {
            (
                dropped.event.clone(),
                dropped.count,
                dropped.example.clone(),
            )
        })
        .collect()
}

#[test]
#[ignore = "needs the converted pod graph units and the behavior graph index"]
fn real_install_object_graph_the_pods_drop_only_the_open_pods_loop_payloads() {
    let root = asset_root();
    let open_loop = "DRSVault111CryopodOpenLP".to_owned();

    let (spouse_pods, _) = engage_every_model(&root, STAGES_CYCLE_PROJECT);
    let spouse_pod = spouse_pods.first().expect("a model engages the graph");
    assert_eq!(dropped_payloads(spouse_pod), []);
    assert_eq!(
        dropped_payloads(&engage_the_player_pod(&root)),
        [
            ("SoundPlay".to_owned(), 2, open_loop.clone()),
            ("SoundStop".to_owned(), 2, open_loop)
        ]
    );
}

/// Every converted behavior file under `dir` and its subfolders.
fn behavior_files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in
            std::fs::read_dir(&folder).unwrap_or_else(|error| panic!("{folder:?}: {error}"))
        {
            let path = entry.expect("a folder entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".behavior.json"))
            {
                found.push(path);
            }
        }
    }
    found
}

/// Only sequence generators raise graph events from text keys, so matching a key's case leaves
/// the player's graphs alone while none of them has one.
#[test]
#[ignore = "needs the converted actor behavior files in the install"]
fn real_install_object_graph_the_player_graphs_have_no_sequence_generator() {
    let character = std::path::Path::new(&asset_root()).join("meshes/Actors/Character");
    let (files, with_sequences) = files_with_sequence_generators(&character);
    assert!(files > 0, "no behavior file under {character:?}");

    assert_eq!(with_sequences, Vec::<String>::new(), "of {files} files");
}

/// The scan of the player's graphs finds a sequence generator where one exists: the object
/// graph the pods run has one.
#[test]
#[ignore = "needs the converted stages cycle behavior file in the install"]
fn real_install_object_graph_the_sequence_generator_scan_finds_the_stages_cycle() {
    let stages = std::path::Path::new(&asset_root()).join("meshes/GenericBehaviors/StagesCycle");

    let (files, with_sequences) = files_with_sequence_generators(&stages);

    assert!(files > 0, "no behavior file under {stages:?}");
    assert_eq!(with_sequences.len(), files, "{with_sequences:?}");
}

/// How many behavior files lie under `dir`, and which of them hold a sequence generator.
fn files_with_sequence_generators(dir: &std::path::Path) -> (usize, Vec<String>) {
    let files = behavior_files_under(dir);
    let with_sequences = files
        .iter()
        .filter(|path| {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
            let file: BehaviorFile =
                serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path:?}: {error}"));
            file.nodes
                .iter()
                .any(|node| node.class == "BGSGamebryoSequenceGenerator")
        })
        .map(|path| path.display().to_string())
        .collect();
    (files.len(), with_sequences)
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
    let mut graph = engaged_pod(&root, &model, &rig);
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

#[test]
#[ignore = "needs the converted pod model, graph unit and behavior graph index in the install"]
fn real_install_object_graph_the_spouse_pod_pusher_holds_between_open_and_close() {
    let root = asset_root();
    let model = glb_key(POD_MODEL);
    let rig = pod_rig(&root, &model);
    let joint = usize::from(
        rig.asset
            .skeleton
            .index_of(PUSHER)
            .expect("the pusher joint"),
    );
    let mut graph = engaged_pod(&root, &model, &rig);
    graph.tick(0.0).unwrap();
    graph.send_event(OPEN_EVENT).unwrap();
    let mut elapsed = 0.0;
    let mut last_opening = None;
    while graph.state_path() == OPENING_STATE {
        assert!(elapsed < 2.0 * OPENING_SECONDS, "{OPEN_STATE} never came");
        last_opening = Some(graph.pose()[joint].translation);
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
    }
    assert_eq!(graph.state_path(), OPEN_STATE);
    let opened = last_opening.expect("the pod was opening");
    let rest = rig.asset.skeleton.rest_pose()[joint].translation;
    assert!(
        opened.distance(rest) > PUSHER_OUT_MIN,
        "the open lifted the plug: {rest} -> {opened} (engine units)"
    );

    for frame in 0..=(HELD_CHECK_SECONDS / TICK_SECONDS).ceil() as usize {
        let now = graph.pose()[joint].translation;
        assert!(
            now.distance(opened) < PUSHER_HOLD_TOLERANCE,
            "frame {frame} of {OPEN_STATE}: the pusher is at {now}, the open left it at {opened}"
        );
        graph.tick(TICK_SECONDS).unwrap();
    }
}

/// One model the index engages an allowed graph for, as the install has it: whether it has clips,
/// the sequences the graph names that it lacks, and its start state.
#[derive(Debug, PartialEq, Eq)]
struct ModelOutline {
    model: String,
    unresolved: Vec<String>,
    start_state: Option<String>,
}

fn outline_of(engaged: &EngagedModel) -> ModelOutline {
    ModelOutline {
        model: engaged.model.clone(),
        unresolved: engaged.unresolved_sequences(),
        start_state: Some(engaged.graph.state_path()),
    }
}

fn without_clips_outline(model: String) -> ModelOutline {
    ModelOutline {
        model,
        unresolved: Vec::new(),
        start_state: None,
    }
}

/// `(model, unresolved sequences, start state)`; `None` as the start state for a model without
/// clips, which never animates.
type Expected<'a> = (&'a str, &'a [&'a str], Option<&'a str>);

fn expected_outlines(project: &str) -> Vec<Expected<'static>> {
    const PICKUP: &[Expected] = &[(PICKUP_MODEL, &[], Some("AnimIdle01"))];
    const ELEVATOR: &[Expected] = &[
        (
            "interiors/vault/rooms/vltelevator/vltelevator.nif",
            &[],
            Some(START_STATE),
        ),
        (
            "interiors/vault/rooms/vltelevator/vltelevatorexterior.nif",
            &["Stage2Idle"],
            Some(START_STATE),
        ),
        (
            "interiors/vault/rooms/vltoutsideentranceexterior01.nif",
            &[],
            None,
        ),
    ];
    const PLAYER_POD: &[Expected] = &[
        (PLAYER_POD_MODEL, &[], Some("UnoccupiedIdle")),
        (POD_SCENE_MARKER_MODEL, &[], None),
    ];
    const SPOUSE_POD_ALTERNATES: &[&str] = &["Stage1Alternate", "Stage1AlternateTransition"];
    const STAGES_CYCLE: &[Expected] = &[
        (
            "furniture/cryopod/cryopod00.nif",
            SPOUSE_POD_ALTERNATES,
            Some(START_STATE),
        ),
        ("furniture/cryopod/cryopod01interior.nif", &[], None),
        (
            "furniture/cryopod/cryopod02.nif",
            SPOUSE_POD_ALTERNATES,
            Some(START_STATE),
        ),
        (
            "interiors/industrial/catwalks/animated/indcat1wayextendable01.nif",
            SPOUSE_POD_ALTERNATES,
            Some(START_STATE),
        ),
        ("loadscreenart/cryopodloadscreenart01.nif", &[], None),
        (
            "traps/traptrigplatescale01.nif",
            SPOUSE_POD_ALTERNATES,
            Some(START_STATE),
        ),
    ];
    const GEAR_DOOR: &[Expected] = &[
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoor01.nif",
            &["stage4"],
            Some(DOOR_START_STATE),
        ),
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoor02.nif",
            &["stage4"],
            Some(DOOR_START_STATE),
        ),
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoor114.nif",
            &["Stage0", "stage4"],
            Some(DOOR_START_STATE),
        ),
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoor75.nif",
            &["stage4"],
            Some(DOOR_START_STATE),
        ),
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoor95.nif",
            &["Stage0", "stage4"],
            Some(DOOR_START_STATE),
        ),
        (
            "interiors/vault/doors/vltgeardoor/vltgeardoorstatic01.nif",
            &[],
            None,
        ),
    ];
    const STAGES_WITH_LOOPS: &[Expected] = &[
        (
            "actors/mirelurk/characterassets/mirelurkdirt01.nif",
            &[],
            None,
        ),
        (
            "actors/mirelurk/characterassets/mirelurkwater01.nif",
            &[],
            None,
        ),
        (
            "actors/mirelurkhunter/characterassets/mirelurkhunterdirt.nif",
            &[],
            None,
        ),
        (
            "actors/mirelurkhunter/characterassets/mirelurkhunterwater.nif",
            &[],
            None,
        ),
        (
            "actors/mirelurkking/characterassets/mirelurk_king_meshdirt.nif",
            &[],
            None,
        ),
        (
            "actors/mirelurkking/characterassets/mirelurk_king_meshwater.nif",
            &[],
            None,
        ),
        (
            "actors/powerarmor/characterassets/powerarmorcoreglowparticles.nif",
            &[],
            None,
        ),
        ("clothes/lorenzo/crowngo.nif", &[], None),
        (
            "effects/breakablerockwallgateslump.nif",
            &[
                "stage2",
                "stage2Loop",
                "stage3",
                "stage3Loop",
                "stage4",
                "stage4Loop",
            ],
            Some(LOOPS_START_STATE),
        ),
        ("effects/ms09generatorfx.nif", &[], Some(LOOPS_START_STATE)),
        (
            "effects/rrexplodingbrickdoor.nif",
            &["stage4", "stage4Loop"],
            Some(LOOPS_START_STATE),
        ),
        (DOOR_PANEL_MODEL, &["stage4Loop"], Some(LOOPS_START_STATE)),
        ("props/tinkertomscanner/tinkertomequipment.nif", &[], None),
        (
            "props/tinkertomscanner/tinkertomscanner.nif",
            &["stage4", "stage4Loop"],
            Some(LOOPS_START_STATE),
        ),
        ("setdressing/barrelflammable/barrelflammable.nif", &[], None),
        (
            "setdressing/barrelflammable/barrelflammablevert.nif",
            &[],
            None,
        ),
        (
            OXYGEN_TANK_MODEL,
            &["stage3", "stage3Loop", "stage4", "stage4Loop"],
            Some(LOOPS_START_STATE),
        ),
    ];
    match project {
        STAGES_WITH_LOOPS_PROJECT => STAGES_WITH_LOOPS.to_vec(),
        GEAR_DOOR_PROJECT => GEAR_DOOR.to_vec(),
        STAGES_CYCLE_PROJECT => STAGES_CYCLE.to_vec(),
        PICKUP_PROJECT => PICKUP.to_vec(),
        PLAYER_POD_PROJECT => PLAYER_POD.to_vec(),
        ELEVATOR_PROJECT => ELEVATOR.to_vec(),
        _ => Vec::new(),
    }
}

/// Every model of every allowed graph, as the install outlines it, sorted by model.
fn install_outlines(root: &str, project: &str) -> Vec<ModelOutline> {
    let (engaged, without_clips) = engage_every_model(root, project);
    let mut outlines: Vec<ModelOutline> = engaged
        .iter()
        .map(outline_of)
        .chain(without_clips.into_iter().map(without_clips_outline))
        .collect();
    outlines.sort_by(|a, b| a.model.cmp(&b.model));
    outlines
}

#[test]
#[ignore = "needs the converted graph units, the models and the behavior graph index"]
fn real_install_object_graph_every_model_of_each_allowed_graph_loads_engages_and_poses() {
    let root = asset_root();
    let installed: Vec<(&str, Vec<ModelOutline>)> =
        super::object_graph::allow_list::ALLOWED_PROJECTS
            .iter()
            .map(|project| (*project, install_outlines(&root, project)))
            .collect();
    for (project, outlines) in &installed {
        for outline in outlines {
            println!("{project}: {outline:?}");
        }
    }
    for (project, outlines) in installed {
        let mut expected: Vec<ModelOutline> = expected_outlines(project)
            .into_iter()
            .map(|(model, unresolved, start_state)| ModelOutline {
                model: model.to_owned(),
                unresolved: unresolved.iter().map(|name| (*name).to_owned()).collect(),
                start_state: start_state.map(str::to_owned),
            })
            .collect();
        expected.sort_by(|a, b| a.model.cmp(&b.model));
        assert_eq!(outlines, expected, "{project}");
    }
}

/// Why a model of an allowed graph has no clip to play, read from the model's blocks in the
/// game's archives.
#[derive(Debug, PartialEq)]
enum NoClip {
    /// CONVERSION GAP: its controller manager's sequences drive only float, bool and colour
    /// channels, which the original plays and the converter, exporting transform channels only,
    /// drops.
    NonTransformChannelsNotExported,
    /// The game's data: one stand-alone transform controller and no sequence for a graph to name.
    StandAloneController,
    /// The game's data: the model has no controller at all.
    NoController,
}

/// The models of `StagesWithLoops` and the gear door that have no clip, each with the reason.
const MODELS_WITHOUT_CLIPS: &[(&str, NoClip)] = &[
    (
        "actors/mirelurk/characterassets/mirelurkdirt01.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/mirelurk/characterassets/mirelurkwater01.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/mirelurkhunter/characterassets/mirelurkhunterdirt.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/mirelurkhunter/characterassets/mirelurkhunterwater.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/mirelurkking/characterassets/mirelurk_king_meshdirt.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/mirelurkking/characterassets/mirelurk_king_meshwater.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "actors/powerarmor/characterassets/powerarmorcoreglowparticles.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "clothes/lorenzo/crowngo.nif",
        NoClip::NonTransformChannelsNotExported,
    ),
    (
        "interiors/vault/doors/vltgeardoor/vltgeardoorstatic01.nif",
        NoClip::StandAloneController,
    ),
    (
        "props/tinkertomscanner/tinkertomequipment.nif",
        NoClip::StandAloneController,
    ),
    (
        "setdressing/barrelflammable/barrelflammable.nif",
        NoClip::NoController,
    ),
    (
        "setdressing/barrelflammable/barrelflammablevert.nif",
        NoClip::NoController,
    ),
];

#[test]
#[ignore = "needs the converted graph units, the models and the behavior graph index"]
fn real_install_object_graph_the_models_without_clips_are_the_ones_with_a_known_reason() {
    let root = asset_root();
    let mut without: Vec<String> = [STAGES_WITH_LOOPS_PROJECT, GEAR_DOOR_PROJECT]
        .iter()
        .flat_map(|project| engage_every_model(&root, project).1)
        .collect();
    without.sort();
    let mut pinned: Vec<&str> = MODELS_WITHOUT_CLIPS
        .iter()
        .map(|(model, _)| *model)
        .collect();
    pinned.sort_unstable();

    assert_eq!(
        without.iter().map(String::as_str).collect::<Vec<_>>(),
        pinned
    );
    let gap = MODELS_WITHOUT_CLIPS
        .iter()
        .filter(|(_, reason)| *reason == NoClip::NonTransformChannelsNotExported)
        .count();
    println!(
        "{gap} of {} models without clips are a conversion gap",
        pinned.len()
    );
}

const GEAR_DOOR_PROJECT: &str = "interiors/vault/doors/vltgeardoor/vltgeardoor01.hkx";
const DOOR_START_STATE: &str = "stage1State";
const STAGES_WITH_LOOPS_PROJECT: &str = "genericbehaviors/stageswithloops/stageswithloops.hkx";
const LOOPS_START_STATE: &str = "stage1State";
const DOOR_PANEL_MODEL: &str = "interiors/vault/vault111/setdressing/v111geardoorconsole01.nif";
const OXYGEN_TANK_MODEL: &str = "setdressing/oxygentank/oxygentank.nif";
/// The `vltgeardoor02` model, which the gear door graph also runs.
const SECOND_GEAR_DOOR_MODEL: &str = "interiors/vault/doors/vltgeardoor/vltgeardoor02.nif";
/// Above the small turn that the first key of the converted `Stage1` sequence gives
/// `SpinnerInner` from the rest pose; nothing else differs.
const LOAD_POSE_DEGREES: f32 = 0.2;
/// Engine units (1 engine unit = 10 game units).
const LOAD_POSE_UNITS: f32 = 0.01;

/// The joints whose start pose differs from the rest pose beyond the tolerances, with the angle
/// in degrees and the distance in engine units.
fn start_pose_departures(engaged: &EngagedModel) -> Vec<(String, f32, f32)> {
    let names = engaged.rig.asset.skeleton.names();
    engaged
        .graph
        .pose()
        .iter()
        .zip(engaged.rig.rest_local())
        .zip(names)
        .map(|((pose, rest), name)| {
            (
                name.clone(),
                pose.rotation.angle_between(rest.rotation).to_degrees(),
                pose.translation.distance(rest.translation),
            )
        })
        .filter(|(_, degrees, units)| *degrees > LOAD_POSE_DEGREES || *units > LOAD_POSE_UNITS)
        .collect()
}

#[test]
#[ignore = "needs the converted gear door models, their graph unit and the behavior graph index"]
fn real_install_object_graph_the_vltgeardoor02_model_keeps_its_load_pose() {
    let root = asset_root();
    let (engaged, _) = engage_every_model(&root, GEAR_DOOR_PROJECT);
    let door = engaged
        .iter()
        .find(|engaged| engaged.model == SECOND_GEAR_DOOR_MODEL)
        .expect("vltgeardoor02 engages the gear door graph");

    assert_eq!(door.graph.state_path(), DOOR_START_STATE);
    assert_eq!(start_pose_departures(door), Vec::new());
}

/// Every gear door model with clips leaves its start state on `Stage2` and comes to rest: a graph
/// that comes to rest plays each of its clips at most once on the way, so the longest it may
/// take is the sum of the model's clip lengths and one tick.
#[test]
#[ignore = "needs the converted gear door models, their graph unit and the behavior graph index"]
fn real_install_object_graph_every_gear_door_model_comes_to_rest_after_stage2() {
    let root = asset_root();
    let (mut engaged, _) = engage_every_model(&root, GEAR_DOOR_PROJECT);
    assert!(!engaged.is_empty());
    for door in &mut engaged {
        let model = &door.model;
        let limit = door
            .rig
            .asset
            .clips
            .iter()
            .map(super::clip::Clip::duration)
            .sum::<f32>()
            + TICK_SECONDS;
        send_accepted(&mut door.graph, "Stage2");
        let mut elapsed = 0.0;
        while !door.graph.is_settled() {
            assert!(elapsed < limit, "{model}: Stage2 never comes to rest");
            door.graph.tick(TICK_SECONDS).unwrap();
            elapsed += TICK_SECONDS;
        }
        let path = door.graph.state_path();
        println!("{model}: at rest in {path} after {elapsed} s");
        assert_ne!(path, DOOR_START_STATE, "{model}");
    }
}

/// Ticks at 60 frames a second until `name`, or a name that differs from it only in case, reaches the
/// stream, at most `limit` seconds; when it came, counted from the call.
fn seconds_until_raised(graph: &mut ObjectGraph, name: &str, limit: f32) -> Option<f32> {
    let mut elapsed = 0.0;
    while elapsed < limit {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        if graph
            .take_stream()
            .iter()
            .any(|raised| crate::papyrus::same_animation_event(raised, name))
        {
            return Some(elapsed);
        }
    }
    None
}

/// How long a graph object is given to leave its start state after it loads.
const LEAVE_START_LIMIT_SECONDS: f32 = 5.0;

/// Ticks at 60 frames a second until the graph is out of the state it is in, at most `limit`
/// seconds; how long that took.
fn leave_state(graph: &mut ObjectGraph, limit: f32) -> Option<f32> {
    let state = graph.state_path();
    let mut elapsed = 0.0;
    while elapsed < limit {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        if graph.state_path() != state {
            return Some(elapsed);
        }
    }
    None
}

/// `Stage2` raises `End` at the end of its clip, then `Stage3` raises `stage4`: the panel's
/// graph chains `Stage3` into its loop, whose key raises `stage4`.
#[test]
#[ignore = "needs the converted Vault 111 door panel, its graph unit and the behavior graph index"]
fn real_install_object_graph_the_door_panel_raises_end_and_then_stage4() {
    let root = asset_root();
    let (mut engaged, _) = engage_every_model(&root, STAGES_WITH_LOOPS_PROJECT);
    let panel = engaged
        .iter_mut()
        .find(|engaged| engaged.model == DOOR_PANEL_MODEL)
        .expect("the door panel engages StagesWithLoops");
    let left = leave_state(&mut panel.graph, LEAVE_START_LIMIT_SECONDS);
    println!(
        "left the start state after {left:?} s for {}",
        panel.graph.state_path()
    );
    assert_eq!(panel.graph.state_path(), "stage1LoopState");
    panel.graph.take_stream();

    send_accepted(&mut panel.graph, "Stage2");
    let flip = panel.duration_of("Stage2");
    let ended = seconds_until_raised(&mut panel.graph, "End", 2.0 * flip + 1.0)
        .expect("the panel's Stage2 ends with end");
    println!(
        "End after {ended} s ({flip} s clip), then {}",
        panel.graph.state_path()
    );
    assert!(
        (ended - flip).abs() <= TICK_SECONDS + 1e-3,
        "End after {ended} s, Stage2 lasts {flip} s"
    );

    send_accepted(&mut panel.graph, "Stage3");
    let push = panel.duration_of("Stage3") + panel.duration_of("Stage3Loop");
    let stage4 = seconds_until_raised(&mut panel.graph, "stage4", 2.0 * push + 1.0)
        .expect("the panel raises stage4 after Stage3");
    println!(
        "stage4 after {stage4} s ({push} s of clips), then {}",
        panel.graph.state_path()
    );
    assert!(
        (stage4 - push).abs() <= 2.0 * TICK_SECONDS + 1e-3,
        "stage4 after {stage4} s, Stage3 and its loop last {push} s"
    );
    assert!(
        panel
            .graph
            .annotations()
            .iter()
            .any(|key| key.text.eq_ignore_ascii_case("stage4") && key.event.is_some()),
        "the text key stage4 raised the graph event of that name: {:?}",
        panel.graph.annotations()
    );
    assert_eq!(panel.graph.state_path(), "stage4State");
}

const GEAR_DOOR_MODEL: &str = "interiors/vault/doors/vltgeardoor/vltgeardoor01.nif";

/// Ticks at 60 frames a second until a tick crossed the text key `text`, at most `limit` seconds;
/// when it came, counted from the call, and whether the key raised a graph event.
fn seconds_until_text_key(graph: &mut ObjectGraph, text: &str, limit: f32) -> Option<(f32, bool)> {
    let mut elapsed = 0.0;
    while elapsed < limit {
        graph.tick(TICK_SECONDS).unwrap();
        elapsed += TICK_SECONDS;
        if let Some(key) = graph.annotations().iter().find(|key| key.text == text) {
            return Some((elapsed, key.event.is_some()));
        }
    }
    None
}

/// `KlaxonStop` is a graph event of the gear door that its `Stage2`
/// sequence raises through the text key of that name, which stays visible with its text.
#[test]
#[ignore = "needs the converted gear door models, their graph unit and the behavior graph index"]
fn real_install_object_graph_the_gear_door_raises_klaxon_stop_through_its_text_key() {
    let root = asset_root();
    let (mut engaged, _) = engage_every_model(&root, GEAR_DOOR_PROJECT);
    let door = engaged
        .iter_mut()
        .find(|engaged| engaged.model == GEAR_DOOR_MODEL)
        .expect("the gear door engages its graph");
    send_accepted(&mut door.graph, "Stage2");
    door.graph.take_stream();

    let limit = door.duration_of("Stage2") + 1.0;

    let (seconds, raised_an_event) = seconds_until_text_key(&mut door.graph, "KlaxonStop", limit)
        .expect("Stage2 crosses the text key KlaxonStop");

    println!("KlaxonStop after {seconds} s");
    assert!(raised_an_event, "the text key raised no graph event");
    let raised = door.graph.take_stream();
    assert_eq!(
        raised.iter().filter(|name| *name == "KlaxonStop").count(),
        1,
        "{raised:?}"
    );
}

#[test]
#[ignore = "needs the converted vault door console model, its graph unit and the behavior graph index"]
fn real_install_object_graph_the_vault_door_consoles_keep_their_load_pose() {
    let root = asset_root();
    let (engaged, _) = engage_every_model(&root, STAGES_WITH_LOOPS_PROJECT);
    let console = engaged
        .iter()
        .find(|engaged| engaged.model == DOOR_PANEL_MODEL)
        .expect("the vault door console engages StagesWithLoops");

    assert_eq!(console.graph.state_path(), LOOPS_START_STATE);
    assert_eq!(start_pose_departures(console), Vec::new());
}

/// The models of `StagesWithLoops` that load in `stage1State`.
const MODELS_STARTING_IN_STAGE1: &[&str] = &[
    "effects/breakablerockwallgateslump.nif",
    "effects/ms09generatorfx.nif",
    "effects/rrexplodingbrickdoor.nif",
    "interiors/vault/vault111/setdressing/v111geardoorconsole01.nif",
    "props/tinkertomscanner/tinkertomscanner.nif",
    "setdressing/oxygentank/oxygentank.nif",
];

/// The models that start in `stage1State` refuse `Stage2` in the frame they load and take it once
/// the state's `Stage1` clip has ended, within a frame or two. A `Stage2` sent at
/// load is refused.
#[test]
#[ignore = "needs the converted stages-with-loops models, their graph unit and the behavior graph index"]
fn real_install_object_graph_the_stages_with_loops_models_refuse_stage2_until_stage1_has_ended() {
    let root = asset_root();
    let (mut engaged, _) = engage_every_model(&root, STAGES_WITH_LOOPS_PROJECT);
    let mut checked = Vec::new();
    for engaged in engaged
        .iter_mut()
        .filter(|engaged| engaged.graph.state_path() == LOOPS_START_STATE)
    {
        let model = engaged.model.clone();
        let refused = engaged.graph.send_event("Stage2").unwrap();
        assert!(
            matches!(
                refused,
                EventReply::Ignored(IgnoredEvent::NotAcceptedInState { .. })
            ),
            "{model}: {refused:?}"
        );

        let stage1 = engaged.duration_of("Stage1");
        let left = leave_state(&mut engaged.graph, stage1 + 2.0 * TICK_SECONDS)
            .unwrap_or_else(|| panic!("{model}: still in {LOOPS_START_STATE} after Stage1"));
        println!("{model}: refuses Stage2 for {left} s (Stage1 {stage1} s)");
        assert!(
            left >= stage1 - TICK_SECONDS,
            "{model}: Stage2 is taken after {left} s, before Stage1 of {stage1} s has ended"
        );

        assert!(
            matches!(
                engaged.graph.send_event("Stage2").unwrap(),
                EventReply::Accepted { .. }
            ),
            "{model}: Stage2 after Stage1"
        );
        checked.push(model);
    }
    checked.sort();
    assert_eq!(checked, MODELS_STARTING_IN_STAGE1);
}
