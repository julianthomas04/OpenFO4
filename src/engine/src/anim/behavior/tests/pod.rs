//! A synthetic copy of the spouse pod's graph shape, shared by the tests that run it.

use super::*;

/// `Stage2` plays `Stage2Transition`, whose last text key moves on to the looping `Stage2`;
/// `Stage1` plays back through `Stage1Transition`. Entering `stage2State` raises `Entered`.
/// Returns the graph and the id of its root.
pub(crate) fn pod_graph() -> (Graph, i32) {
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
    (graph, machine)
}

/// The model's sequences for [`pod_graph`]; the pose of each holds `Root` at x = 1 (`Stage1`),
/// 2 (`Stage2Transition`), 3 (`Stage2`) and 4 (`Stage1Transition`).
pub(crate) fn pod_sequences() -> Vec<Clip> {
    pod_sequences_lasting(2.0, 2.0)
}

/// [`pod_sequences`] with the given lengths of `Stage2Transition` and `Stage1Transition`, the
/// last text key of each at its clip's end.
pub(crate) fn pod_sequences_lasting(opening: f32, closing: f32) -> Vec<Clip> {
    vec![
        held_clip("Stage1", 0.1, 1.0, Cycle::Clamp, vec![]),
        held_clip(
            "Stage2Transition",
            opening,
            2.0,
            Cycle::Clamp,
            vec![
                marker(0.0, "SoundPlay.FixtureOpen"),
                marker(opening, "TransitionComplete"),
            ],
        ),
        held_clip("Stage2", 1.0, 3.0, Cycle::Loop, vec![]),
        held_clip(
            "Stage1Transition",
            closing,
            4.0,
            Cycle::Clamp,
            vec![marker(closing, "TransitionComplete")],
        ),
    ]
}

pub(crate) fn pod() -> (BehaviorFile, TestClips) {
    let (graph, root) = pod_graph();
    let clips = pod_sequences()
        .into_iter()
        .fold(TestClips::default(), |clips, clip| {
            let name = clip.name().to_owned();
            clips.with(&name, clip)
        });
    (graph.file(root), clips)
}
