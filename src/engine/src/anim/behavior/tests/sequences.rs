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
