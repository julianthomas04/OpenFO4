use super::*;
use crate::anim::behavior::{AnnotationFilter, Value};
use crate::audio::test_support::SharedBuffer;

fn looping_ramp_with_markers(
    markers: Vec<crate::anim::clip::Marker>,
    mode: &str,
) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let speed = graph.variable("Speed", "real", json!(1.0));
    let clip = graph.clip("Ramp", "Ramp.hkx", mode);
    graph.bind(clip, "playbackSpeed", speed);
    let ramp = ramp_clip("Ramp", 1.0);
    let clip_with_markers = Clip::new(
        "Ramp".to_owned(),
        1.0,
        Cycle::Loop,
        ramp.tracks().to_vec(),
        markers,
    )
    .unwrap();
    (
        graph.file(clip),
        TestClips::default().with("Ramp.hkx", clip_with_markers),
    )
}

fn texts(output: &AnimOutput) -> Vec<&str> {
    output.annotations.iter().map(|a| a.text.as_str()).collect()
}

#[test]
fn markers_at_the_start_and_end_of_a_loop_fire_once_per_cycle() {
    let (file, mut clips) =
        looping_ramp_with_markers(vec![marker(0.0, "Start"), marker(1.0, "End")], "looping");
    let mut instance = instance(&file, &mut clips);
    let mut fired = Vec::new();
    for _ in 0..8 {
        let output = tick(&mut instance, 0.25);
        fired.extend(texts(&output).into_iter().map(str::to_owned));
    }
    assert_eq!(fired, ["Start", "End", "Start", "End", "Start"]);
}

#[test]
fn a_huge_step_on_a_loop_fires_a_bounded_number_of_markers_and_keeps_the_phase() {
    let (file, mut clips) = looping_ramp_with_markers(vec![marker(0.5, "Half")], "looping");
    let mut instance = instance(&file, &mut clips);
    let output = tick_with(&mut instance, 0.25, "Speed", Value::Real(4001.0));
    let count = texts(&output).len();
    assert!((1..=9).contains(&count), "{count} markers");
    assert_close(root_x(&output), 0.25);
}

#[test]
fn a_huge_step_on_a_ping_pong_clip_keeps_position_and_direction() {
    let (file, mut clips) = looping_ramp_with_markers(vec![marker(0.5, "Half")], "pingPong");
    let mut instance = instance(&file, &mut clips);
    let output = tick_with(&mut instance, 0.25, "Speed", Value::Real(4001.0));
    assert!((1..=9).contains(&texts(&output).len()));
    assert_close(root_x(&output), 0.25);
    assert_close(
        root_x(&tick_with(&mut instance, 0.25, "Speed", Value::Real(1.0))),
        0.5,
    );
}

#[test]
fn a_stalled_frame_advances_at_most_ten_seconds() {
    let (file, mut clips) = looping_ramp_with_markers(vec![], "pingPong");
    let mut stalled = instance(&file, &mut clips);
    let mut capped = instance(&file, &mut clips);
    assert_close(
        root_x(&tick(&mut stalled, 1000.25)),
        root_x(&tick(&mut capped, 10.0)),
    );
    assert_close(root_x(&tick(&mut stalled, 0.25)), 0.25);
}

#[test]
fn a_negative_speed_plays_a_loop_backwards() {
    let (file, mut clips) = looping_ramp_with_markers(vec![marker(0.5, "Half")], "looping");
    let mut instance = instance(&file, &mut clips);
    let first = tick_with(&mut instance, 0.25, "Speed", Value::Real(-1.0));
    assert_close(root_x(&first), 0.75);
    assert_eq!(texts(&first), Vec::<&str>::new());
    let second = tick(&mut instance, 0.3);
    assert_close(root_x(&second), 0.45);
    assert_eq!(texts(&second), ["Half"]);
}

#[test]
fn a_selector_crossfades_to_a_newly_selected_generator() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let pick = graph.variable("Pick", "int32", json!(0));
    let first = graph.clip("First", "First.hkx", "looping");
    let second = graph.clip("Second", "Second.hkx", "looping");
    let effect = graph.blend_effect(1.0, "linear");
    let selector = graph.node(
        "hkbManualSelectorGenerator",
        Some("Pick"),
        json!({ "generators": [first, second], "selectedGeneratorIndex": 0, "indexSelector": null,
                "selectedIndexCanChangeAfterActivate": true, "generatorChangedTransitionEffect": effect }),
    );
    graph.bind(selector, "selectedGeneratorIndex", pick);
    let mut clips = TestClips::default()
        .with("First.hkx", constant_clip("First", 1.0, 1.0))
        .with("Second.hkx", constant_clip("Second", 1.0, 3.0));
    let mut instance = instance(&graph.file(selector), &mut clips);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);
    assert_close(
        root_x(&tick_with(&mut instance, 0.25, "Pick", Value::Int(1))),
        1.5,
    );
    assert_close(root_x(&tick(&mut instance, 1.0)), 3.0);
}

#[test]
fn a_crossfade_from_a_full_pose_into_a_delta_keeps_only_the_delta() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let effect = graph.blend_effect(1.0, "linear");
    let full_clip = graph.clip("FullClip", "Full.hkx", "looping");
    let delta_clip_node = graph.clip("DeltaClip", "Delta.hkx", "looping");
    let full = graph.state(
        "Full",
        0,
        full_clip,
        vec![transition_with(go, 1, None, Some(effect), &[])],
    );
    let delta = graph.state("Delta", 1, delta_clip_node, vec![]);
    let machine = graph.machine("Machine", &[full, delta], 0, vec![]);
    let mut clips = TestClips::default()
        .with("Full.hkx", constant_clip("Full", 1.0, 1.0))
        .with_additive("Delta.hkx", delta_clip("Delta", 2.0));
    let mut instance = instance(&graph.file(machine), &mut clips);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);
    // The fading-out full pose cannot mix with a delta; the delta, a quarter in, applies to the
    // reference pose.
    assert_close(root_x(&tick_event(&mut instance, 0.25, "Go")), REST_X + 0.5);
}

#[test]
fn a_bone_switch_overlays_each_child_on_its_bones() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let body_clip = graph.clip("BodyClip", "Body.hkx", "looping");
    let arm_clip = graph.clip("ArmClip", "Arm.hkx", "looping");
    let arm_only = graph.node(
        "hkbBoneWeightArray",
        None,
        json!({ "boneWeights": { "Arm": 1.0 } }),
    );
    let arm_data = graph.node(
        "BSBoneSwitchGeneratorBoneData",
        None,
        json!({ "generator": arm_clip, "boneWeights": arm_only }),
    );
    let switch = graph.node(
        "BSBoneSwitchGenerator",
        Some("Switch"),
        json!({ "defaultGenerator": body_clip, "children": [arm_data] }),
    );
    let mut clips = TestClips::default()
        .with(
            "Body.hkx",
            clip_on("Body", 1.0, &[("Root", 1.0), ("Arm", 1.0)], vec![]),
        )
        .with(
            "Arm.hkx",
            clip_on("Arm", 1.0, &[("Root", 9.0), ("Arm", 9.0)], vec![]),
        );
    let output = tick(&mut instance(&graph.file(switch), &mut clips), 0.1);
    assert_close(root_x(&output), 1.0);
    assert_close(arm_x(&output), 9.0);
}

/// A bone switch over a default that moves `Root` at one unit per second and a child on `Arm`
/// that moves it at two.
fn bone_switch_of_two_ramps() -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let body_clip = graph.clip("BodyClip", "Body.hkx", "looping");
    let arm_clip = graph.clip("ArmClip", "Arm.hkx", "looping");
    let arm_only = graph.node(
        "hkbBoneWeightArray",
        None,
        json!({ "boneWeights": { "Arm": 1.0 } }),
    );
    let arm_data = graph.node(
        "BSBoneSwitchGeneratorBoneData",
        None,
        json!({ "generator": arm_clip, "boneWeights": arm_only }),
    );
    let switch = graph.node(
        "BSBoneSwitchGenerator",
        Some("Switch"),
        json!({ "defaultGenerator": body_clip, "children": [arm_data] }),
    );
    let arm_ramp = Clip::new(
        "Arm".to_owned(),
        1.0,
        Cycle::Loop,
        vec![x_track("Arm", vec![0.0, 1.0], vec![0.0, 2.0])],
        vec![],
    )
    .unwrap();
    (
        graph.file(switch),
        TestClips::default()
            .with("Body.hkx", ramp_clip("Body", 1.0))
            .with("Arm.hkx", arm_ramp),
    )
}

#[test]
fn a_bone_switch_plays_its_default_generator_on() {
    let (file, mut clips) = bone_switch_of_two_ramps();
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);
    assert_close(root_x(&tick(&mut instance, 0.2)), 0.3);
}

#[test]
fn a_bone_switch_plays_the_generator_of_each_child_on() {
    let (file, mut clips) = bone_switch_of_two_ramps();
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);
    assert_close(arm_x(&tick(&mut instance, 0.2)), 0.6);
}

#[test]
fn the_raised_names_list_the_graph_events_before_the_annotations() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let alarm = graph.event("Alarm");
    let timer = graph.node(
        "BSTimerModifier",
        Some("Timer"),
        json!({ "enable": true, "alarmTimeSeconds": 0.1, "alarmEvent": { "id": alarm, "payload": null }, "resetAlarm": false }),
    );
    let clip = graph.clip("Ramp", "Ramp.hkx", "looping");
    let root = graph.modifier_generator(timer, clip);
    let file = graph.file(root);
    let ramp = ramp_clip("Ramp", 1.0);
    let marked = Clip::new(
        "Ramp".to_owned(),
        1.0,
        Cycle::Loop,
        ramp.tracks().to_vec(),
        vec![marker(0.0, "Mark")],
    )
    .unwrap();
    let mut clips = TestClips::default().with("Ramp.hkx", marked);
    let mut instance = instance(&file, &mut clips);
    let output = tick(&mut instance, 0.5);
    let names: Vec<&str> = output
        .raised_names(instance.names(), AnnotationFilter::All)
        .collect();
    assert_eq!(names, ["Alarm", "Mark"]);
}

/// A one-track clip carrying the binding of a two-track clip: it binds, but cannot be sampled.
fn unsampleable(name: &str) -> BoundClip {
    let two_tracks = clip_on(name, 1.0, &[("Root", 9.0), ("Arm", 9.0)], vec![]);
    BoundClip {
        binding: Arc::new(ClipBinding::resolve(&two_tracks, &skeleton()).unwrap()),
        clip: Arc::new(constant_clip(name, 1.0, 9.0)),
        additive: None,
    }
}

#[test]
fn a_clip_that_cannot_be_sampled_holds_the_shown_pose_when_unanimated_channels_hold() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let held_clip = graph.clip("HeldClip", "Held.hkx", "looping");
    let broken_clip = graph.clip("BrokenClip", "Broken.hkx", "looping");
    let held = graph.state("Held", 0, held_clip, vec![transition(go, 1)]);
    let broken = graph.state("Broken", 1, broken_clip, vec![]);
    let machine = graph.machine("M", &[held, broken], 0, vec![]);
    let mut clips = TestClips::default().with("Held.hkx", constant_clip("Held", 1.0, 1.0));
    clips
        .0
        .insert("Broken.hkx".to_owned(), unsampleable("Broken"));
    let mut instance = instance(&graph.file(machine), &mut clips);
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    assert_close(root_x(&tick(&mut instance, 0.1)), 1.0);

    tick_event(&mut instance, 0.0, "Go");
    let output = tick(&mut instance, 0.1);

    assert_eq!(
        output.active_state_path.last().map(|s| &**s),
        Some("Broken")
    );
    assert_close(root_x(&output), 1.0);
}

#[test]
fn a_clip_trigger_relative_to_the_end_is_logged_with_its_name_its_clip_time_and_its_kind() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let done = graph.event("Done");
    let clip = graph.clip_with_triggers(
        "Clip",
        "Clip.hkx",
        "singlePlay",
        vec![trigger(-0.25, done, true)],
    );
    let file = graph.file(clip);
    let mut clips = TestClips::default().with("Clip.hkx", constant_clip("Clip", 2.0, 0.0));
    let mut instance = instance(&file, &mut clips);
    let log = SharedBuffer::default();
    let _capture = log.capture("debug");

    let before = tick(&mut instance, 1.5);
    let before_lines = log.drain();
    let at = tick(&mut instance, 0.5);

    assert_eq!(event_names(&instance, &before), Vec::<String>::new());
    assert!(!before_lines.contains("raised 'Done'"), "{before_lines}");
    assert_eq!(event_names(&instance, &at), ["Done"]);
    let lines = log.drain();
    assert!(
        lines.contains("raised 'Done' at clip time 1.750 s (trigger)"),
        "{lines}"
    );
}
