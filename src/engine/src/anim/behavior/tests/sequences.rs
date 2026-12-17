//! `BGSGamebryoSequenceGenerator`: clips of the model's own animation set played by sequence name.

use super::*;
use crate::anim::behavior::Issue;

#[test]
fn a_sequence_plays_the_clip_its_sequence_name_selects() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Playing", "Wanted");
    let file = graph.file(node);
    let mut clips = TestClips::default()
        .with(
            "Wanted",
            ramp_clip_with("Wanted", 4.0, Cycle::Clamp, vec![]),
        )
        .with("Other", held_clip("Other", 4.0, 99.0, Cycle::Clamp, vec![]));
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 0.25)), 0.25);
}

#[test]
fn a_clamped_sequence_plays_once_and_holds_its_end() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Once", "Ramp");
    let file = graph.file(node);
    let mut clips =
        TestClips::default().with("Ramp", ramp_clip_with("Ramp", 1.0, Cycle::Clamp, vec![]));
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 1.5)), 1.0);
    assert_close(root_x(&tick(&mut instance, 0.5)), 1.0);
    assert_eq!(instance.single_play_left(), Some(0.0));
}

#[test]
fn a_looping_sequence_wraps_and_has_no_end() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Cycling", "Ramp");
    let file = graph.file(node);
    let mut clips =
        TestClips::default().with("Ramp", ramp_clip_with("Ramp", 1.0, Cycle::Loop, vec![]));
    let mut instance = instance(&file, &mut clips);

    assert_close(root_x(&tick(&mut instance, 1.25)), 0.25);
    assert_eq!(instance.single_play_left(), None);
}

#[test]
fn the_time_a_clamped_sequence_has_left_counts_down_to_its_end() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Once", "Ramp");
    let file = graph.file(node);
    let mut clips =
        TestClips::default().with("Ramp", ramp_clip_with("Ramp", 4.0, Cycle::Clamp, vec![]));
    let mut instance = instance(&file, &mut clips);

    tick(&mut instance, 1.0);

    assert_close(instance.single_play_left().unwrap(), 3.0);
}

#[test]
fn a_sequence_the_model_lacks_is_reported_and_yields_the_reference_pose() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Lost", "Stage1Alternate");
    let file = graph.file(node);
    let mut instance = instance(&file, &mut TestClips::default());

    let entries = instance.clip_report().entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].issue,
        Issue::UnresolvedClip {
            animation: "Stage1Alternate".to_owned()
        }
    );
    assert_eq!(root_x(&tick(&mut instance, 0.1)), REST_X);
}

#[test]
fn a_sequence_generator_with_settings_the_interpreter_ignores_is_reported() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.node(
        "BGSGamebryoSequenceGenerator",
        Some("Odd"),
        json!({ "sequenceName": "Ramp", "blendModeFunction": 2, "fPercent": 0.5, "fTimePercent": true }),
    );
    let behavior = compiled(&graph.file(node), &mut TestBehaviors::default());

    let ignored: Vec<_> = behavior
        .report()
        .entries()
        .iter()
        .map(|entry| entry.issue.clone())
        .collect();
    assert_eq!(
        ignored,
        [
            "blendModeFunction of a sequence generator",
            "fPercent of a sequence generator",
            "fTimePercent of a sequence generator"
        ]
        .map(|feature| Issue::IgnoredFeature {
            feature: feature.to_owned()
        })
    );
}

#[test]
fn a_sequence_generator_with_the_usual_settings_reports_nothing() {
    let mut graph = Graph::new("GenericBehaviors/Pod.hkx");
    let node = graph.sequence("Usual", "Ramp");
    let behavior = compiled(&graph.file(node), &mut TestBehaviors::default());

    assert!(behavior.report().is_empty());
}

/// The spouse pod's shape: `Stage2` plays `Stage2Transition`, whose last text key moves on to the
/// looping `Stage2`; `Stage1` plays back through `Stage1Transition`.
fn pod() -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("GenericBehaviors/StagesCycle/Behaviors/Behavior.hkx");
    let stage2 = graph.event("Stage2");
    let complete = graph.event("TransitionComplete");
    let stage1 = graph.event("Stage1");
    let entered = graph.event("Entered");
    let rest = graph.sequence("Stage1Clip", "Stage1");
    let opening = graph.sequence("Stage2TransitionClip", "Stage2Transition");
    let open = graph.sequence("Stage2Clip", "Stage2");
    let closing = graph.sequence("Stage1TransitionClip", "Stage1Transition");
    let rest_state = graph.state("stage1State", 0, rest, vec![transition(stage2, 1)]);
    let opening_state = graph.state(
        "stage2Transition",
        1,
        opening,
        vec![transition(complete, 2)],
    );
    let open_state = graph.state("stage2State", 2, open, vec![transition(stage1, 3)]);
    graph.notify_on_enter(open_state, entered);
    let closing_state = graph.state(
        "stage1Transition",
        3,
        closing,
        vec![transition(complete, 0)],
    );
    let machine = graph.machine(
        "Behavior00",
        &[rest_state, opening_state, open_state, closing_state],
        0,
        vec![],
    );
    let clips = TestClips::default()
        .with(
            "Stage1",
            held_clip("Stage1", 0.1, 1.0, Cycle::Clamp, vec![]),
        )
        .with(
            "Stage2Transition",
            held_clip(
                "Stage2Transition",
                2.0,
                2.0,
                Cycle::Clamp,
                vec![
                    marker(0.0, "SoundPlay.Open"),
                    marker(2.0, "TransitionComplete"),
                ],
            ),
        )
        .with("Stage2", held_clip("Stage2", 1.0, 3.0, Cycle::Loop, vec![]))
        .with(
            "Stage1Transition",
            held_clip(
                "Stage1Transition",
                2.0,
                4.0,
                Cycle::Clamp,
                vec![marker(2.0, "TransitionComplete")],
            ),
        );
    (graph.file(machine), clips)
}

#[test]
fn the_text_key_ending_a_transition_clip_raises_its_event_and_the_graph_moves_on() {
    let (file, mut clips) = pod();
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);

    let started = tick_event(&mut instance, 0.0, "Stage2");
    assert_eq!(started.path(), ["stage2Transition"]);
    let midway = tick(&mut instance, 1.0);
    assert_eq!(midway.path(), ["stage2Transition"]);
    assert!(!event_names(&instance, &midway).contains(&"TransitionComplete".to_owned()));

    let finished = tick(&mut instance, 1.0);
    assert_eq!(finished.path(), ["stage2State"]);
    assert_close(root_x(&finished), 3.0);
    assert!(event_names(&instance, &finished).contains(&"TransitionComplete".to_owned()));
}

#[test]
fn an_annotation_names_the_event_its_text_key_raised_and_other_keys_name_none() {
    let (file, mut clips) = pod();
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);

    let started = tick_event(&mut instance, 0.0, "Stage2");
    let finished = tick(&mut instance, 2.0);

    let sound = &started.annotations[0];
    assert_eq!(sound.text, "SoundPlay.Open");
    assert_eq!(sound.event, None);
    assert!(
        !event_names(&instance, &started)
            .iter()
            .any(|name| name.starts_with("SoundPlay"))
    );
    let complete = &finished.annotations[0];
    assert_eq!(complete.text, "TransitionComplete");
    assert_eq!(
        complete.event,
        instance.names().event_id("TransitionComplete")
    );
}

#[test]
fn a_text_key_event_comes_before_the_events_of_the_state_it_causes() {
    let (file, mut clips) = pod();
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);
    tick_event(&mut instance, 0.0, "Stage2");

    let finished = tick(&mut instance, 2.0);

    assert_eq!(
        event_names(&instance, &finished),
        ["TransitionComplete", "Entered"]
    );
}

#[test]
fn a_text_key_matches_an_event_name_exactly_including_case() {
    let (file, clips) = pod();
    let mut clips = clips.with(
        "Stage2Transition",
        held_clip(
            "Stage2Transition",
            2.0,
            2.0,
            Cycle::Clamp,
            vec![
                marker(2.0, "transitioncomplete"),
                marker(2.0, "TransitionComplete "),
            ],
        ),
    );
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.1);
    tick_event(&mut instance, 0.0, "Stage2");

    let finished = tick(&mut instance, 2.5);

    assert_eq!(finished.path(), ["stage2Transition"]);
    assert!(finished.annotations.iter().all(|note| note.event.is_none()));
    assert!(event_names(&instance, &finished).is_empty());
}

#[test]
fn a_clip_generator_marker_named_like_an_event_raises_nothing() {
    let mut graph = Graph::new("Behaviors/Player.hkx");
    let ping = graph.event("Ping");
    let clip = graph.clip("Loop", "Loop.hkx", "looping");
    let idle = graph.state("Idle", 0, clip, vec![]);
    let other_clip = graph.clip("Other", "Loop.hkx", "looping");
    let other = graph.state("Other", 1, other_clip, vec![]);
    let machine = graph.machine("Machine", &[idle, other], 0, vec![transition(ping, 1)]);
    let file = graph.file(machine);
    let mut clips = TestClips::default().with(
        "Loop.hkx",
        clip_on("Loop", 1.0, &[("Root", 1.0)], vec![marker(0.5, "Ping")]),
    );
    let mut instance = instance(&file, &mut clips);

    let output = tick(&mut instance, 0.75);

    assert_eq!(output.annotations.len(), 1);
    assert_eq!(output.annotations[0].event, None);
    assert!(output.graph_events.is_empty());
    assert_eq!(output.path(), ["Idle"]);
}
