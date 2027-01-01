use super::*;
use crate::anim::behavior::format::BehaviorFile;
use crate::anim::behavior::{DroppedPayload, Issue, NodeLabel};
use crate::audio::test_support::SharedBuffer;

fn logged_by(behavior: &CompiledBehavior) -> String {
    let log = SharedBuffer::default();
    let guard = log.capture("warn");
    behavior.report().log("owner");
    drop(guard);
    log.drain()
}

fn issues(behavior: &CompiledBehavior) -> Vec<(Option<String>, Issue)> {
    behavior
        .report()
        .entries()
        .iter()
        .map(|entry| {
            (
                entry.node.as_ref().and_then(|node| node.name.clone()),
                entry.issue.clone(),
            )
        })
        .collect()
}

#[test]
fn an_unknown_generator_is_reported_and_yields_the_reference_pose() {
    let mut graph = Graph::new("Behaviors/Odd.hkx");
    let odd = graph.node("hkbPoseMatchingGenerator", Some("Matcher"), Json::Null);
    let file = graph.file(odd);
    let behavior = compiled(&file, &mut TestBehaviors::default());
    let entry = &behavior.report().entries()[0];
    assert_eq!(entry.file, "Behaviors/Odd.hkx");
    assert_eq!(
        entry.node,
        Some(NodeLabel {
            id: 0,
            class: "hkbPoseMatchingGenerator".to_owned(),
            name: Some("Matcher".to_owned()),
        })
    );
    assert_eq!(
        entry.issue,
        Issue::UnsupportedClass {
            class: "hkbPoseMatchingGenerator".to_owned()
        }
    );
    let mut instance = BehaviorInstance::new(behavior, 1, &mut TestClips::default());
    let output = tick(&mut instance, 0.1);
    assert_eq!(root_x(&output), REST_X);
    assert_eq!(arm_x(&output), REST_X);
}

#[test]
fn a_missing_behavior_stays_in_the_report_and_gets_no_log_line() {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("Reference"),
        json!({ "behaviorName": "Behaviors\\Gone.hkx" }),
    );
    let behavior = compiled(&graph.file(reference), &mut TestBehaviors::default());

    assert_eq!(
        issues(&behavior),
        [(
            Some("Reference".to_owned()),
            Issue::UnresolvedBehavior {
                name: "Behaviors\\Gone.hkx".to_owned()
            }
        )]
    );
    assert_eq!(logged_by(&behavior).trim(), "");
}

#[test]
fn an_issue_other_than_a_missing_behavior_is_logged_once() {
    let mut graph = Graph::new("Behaviors/Odd.hkx");
    let odd = graph.node("hkbPoseMatchingGenerator", Some("Matcher"), Json::Null);
    let behavior = compiled(&graph.file(odd), &mut TestBehaviors::default());

    let logged = logged_by(&behavior);

    assert_eq!(logged.lines().count(), 1, "{logged}");
    assert!(logged.contains("hkbPoseMatchingGenerator"), "{logged}");
}

#[test]
fn an_opaque_node_of_a_supported_class_is_reported_as_opaque() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let opaque = graph.node("hkbEvaluateExpressionModifier", Some("Eval"), Json::Null);
    let root = graph.modifier_generator(opaque, clip);
    let behavior = compiled(&graph.file(root), &mut TestBehaviors::default());
    assert_eq!(
        issues(&behavior),
        [(
            Some("Eval".to_owned()),
            Issue::OpaqueNode {
                class: "hkbEvaluateExpressionModifier".to_owned()
            }
        )]
    );
}

#[test]
fn pose_refinement_modifiers_are_reported_as_skipped() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let ik = graph.node("hkbFootIkControlsModifier", Some("FootIk"), Json::Null);
    let root = graph.modifier_generator(ik, clip);
    let file = graph.file(root);
    let behavior = compiled(&file, &mut TestBehaviors::default());
    assert_eq!(
        issues(&behavior),
        [(
            Some("FootIk".to_owned()),
            Issue::PoseRefinementSkipped {
                class: "hkbFootIkControlsModifier".to_owned()
            }
        )]
    );
    let mut clips = TestClips::default().with("Idle.hkx", constant_clip("Idle", 1.0, 1.0));
    let mut instance = BehaviorInstance::new(behavior, 1, &mut clips);
    assert_eq!(root_x(&tick(&mut instance, 0.1)), 1.0);
}

#[test]
fn bad_references_unknown_states_and_unsupported_bindings_are_reported() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let flag = graph.variable("Flag", "bool", json!(false));
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    graph.bind(clip, "mode", flag);
    let state = graph.state("Only", 0, clip, vec![transition(7, 0), transition(-1, 5)]);
    let machine = graph.machine("Machine", &[state, 42], 0, vec![]);
    let behavior = compiled(&graph.file(machine), &mut TestBehaviors::default());
    let found = issues(&behavior);
    for expected in [
        (
            Some("Clip".to_owned()),
            Issue::UnsupportedBinding {
                member: "mode".to_owned(),
            },
        ),
        (
            Some("Only".to_owned()),
            Issue::UnknownEvent { id: 7, count: 0 },
        ),
        (
            Some("Machine".to_owned()),
            Issue::DanglingNode { id: 42, count: 3 },
        ),
        (
            Some("Machine".to_owned()),
            Issue::UnknownState { state_id: 5 },
        ),
    ] {
        assert!(
            found.contains(&expected),
            "{expected:?} missing from {found:?}"
        );
    }
}

#[test]
fn an_invalid_expression_is_reported_and_its_transition_never_fires() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let condition = graph.condition("Speed >> 2");
    graph.variable("Speed", "real", json!(5.0));
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let idle = graph.state(
        "Idle",
        0,
        idle_clip,
        vec![transition_with(go, 1, Some(condition), None, &[])],
    );
    let walk = graph.state("Walk", 1, walk_clip, vec![]);
    let machine = graph.machine("Machine", &[idle, walk], 0, vec![]);
    let file = graph.file(machine);
    let behavior = compiled(&file, &mut TestBehaviors::default());
    assert!(matches!(
        &issues(&behavior)[..],
        [(None, Issue::Expression { expression, .. })] if expression == "Speed >> 2"
    ));
    let mut instance = BehaviorInstance::new(behavior, 1, &mut TestClips::default());
    assert_eq!(tick_event(&mut instance, 0.1, "Go").path(), ["Idle"]);
}

#[test]
fn a_missing_clip_is_reported_once_and_yields_the_reference_pose() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Lost", "Lost.hkx", "looping");
    let file = graph.file(clip);
    let mut instance = instance(&file, &mut TestClips::default());
    let entries = instance.clip_report().entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].issue,
        Issue::UnresolvedClip {
            animation: "Lost.hkx".to_owned()
        }
    );
    assert_eq!(root_x(&tick(&mut instance, 0.1)), REST_X);
}

#[test]
fn rebinding_clips_replaces_the_clip_report() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("Late", "Late.hkx", "looping");
    let file = graph.file(clip);
    let mut instance = instance(&file, &mut TestClips::default());
    assert_eq!(instance.clip_report().entries().len(), 1);
    instance
        .bind_clips(&mut TestClips::default().with("Late.hkx", constant_clip("Late", 1.0, 6.0)));
    assert!(instance.clip_report().is_empty());
    assert_close(root_x(&tick(&mut instance, 0.1)), 6.0);
}

#[test]
fn a_file_of_another_schema_is_rejected() {
    let mut file = Graph::new("Behaviors/Test.hkx").file(0);
    file.schema = 2;
    let error = compile(
        &file,
        None,
        None,
        &skeleton(),
        &mut TestBehaviors::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("schema 2"), "{error}");
}

#[test]
fn the_payloads_of_events_are_counted_per_event_name_with_the_first_as_example() {
    let mut graph = Graph::new("Behaviors/Loud.hkx");
    let play = graph.event("SoundPlay");
    let stop = graph.event("SoundStop");
    let open_clip = graph.sequence("OpenClip", "Idle");
    let open = graph.state("open", 0, open_clip, vec![]);
    let closed_clip = graph.sequence("ClosedClip", "Idle");
    let closed = graph.state("closed", 1, closed_clip, vec![]);
    let machine = graph.machine("M", &[open, closed], 0, vec![]);
    let mut document = graph.json(machine);
    let [open, closed] = [open, closed].map(|state| usize::try_from(state).unwrap());
    document["nodes"][open]["fields"]["enterNotifyEvents"] =
        json!([{ "id": play, "payload": "OpenLP" }]);
    document["nodes"][open]["fields"]["exitNotifyEvents"] =
        json!([{ "id": stop, "payload": "OpenLP" }]);
    document["nodes"][closed]["fields"]["enterNotifyEvents"] = json!([
        { "id": play, "payload": "CloseLP.Node" },
        { "id": stop, "payload": null },
        { "id": stop, "payload": "" }
    ]);
    let file: BehaviorFile = serde_json::from_value(document).unwrap();

    let behavior = compiled(&file, &mut TestBehaviors::default());

    let dropped = |event: &str, count, example: &str| DroppedPayload {
        event: event.to_owned(),
        count,
        example: example.to_owned(),
    };
    assert_eq!(
        behavior.dropped_payloads(),
        [
            dropped("SoundPlay", 2, "OpenLP"),
            dropped("SoundStop", 1, "OpenLP")
        ]
    );
}

#[test]
fn a_graph_whose_events_carry_no_payload_drops_none() {
    let mut graph = Graph::new("Behaviors/Quiet.hkx");
    let entered = graph.event("Entered");
    let clip = graph.sequence("IdleClip", "Idle");
    let idle = graph.state("idle", 0, clip, vec![]);
    graph.notify_on_enter(idle, entered);
    let machine = graph.machine("M", &[idle], 0, vec![]);

    let behavior = compiled(&graph.file(machine), &mut TestBehaviors::default());

    assert_eq!(behavior.dropped_payloads(), []);
}
