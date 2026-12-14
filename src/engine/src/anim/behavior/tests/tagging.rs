use super::*;

/// `generator` under a `BSiStateTaggingGenerator` that tags `state` at `priority`.
fn tagged(graph: &mut Graph, generator: i32, state: i32, priority: i32) -> i32 {
    graph.node(
        "BSiStateTaggingGenerator",
        Some("Tag"),
        json!({ "defaultGenerator": generator, "iStateToSetAs": state, "iPriorityToSetAs": priority }),
    )
}

fn clips() -> TestClips {
    TestClips::default()
        .with("Stand.hkx", constant_clip("Stand", 1.0, 1.0))
        .with("Sneak.hkx", constant_clip("Sneak", 1.0, 2.0))
}

/// The 10mm's nesting: a pistol tag (9, priority 1) around a gun tag (1, priority 0) around the
/// states `Stand` and `Sneak`, the latter tagged 3 at priority 5. `Go` and `Back` switch states.
fn pistol_like() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Pistol.hkx");
    let go = graph.event("Go");
    let back = graph.event("Back");
    let stand_clip = graph.clip("StandClip", "Stand.hkx", "looping");
    let sneak_clip = graph.clip("SneakClip", "Sneak.hkx", "looping");
    let sneak_tagged = tagged(&mut graph, sneak_clip, 3, 5);
    let stand = graph.state("Stand", 0, stand_clip, vec![transition(go, 1)]);
    let sneak = graph.state("Sneak", 1, sneak_tagged, vec![transition(back, 0)]);
    let machine = graph.machine("Gun", &[stand, sneak], 0, vec![]);
    let gun = tagged(&mut graph, machine, 1, 0);
    let pistol = tagged(&mut graph, gun, 9, 1);
    graph.file(pistol)
}

#[test]
fn the_active_tag_of_the_highest_priority_is_the_graphs_tag_and_drops_when_its_state_is_left() {
    let mut instance = instance(&pistol_like(), &mut clips());

    let standing = tick(&mut instance, 0.1);
    assert_close(root_x(&standing), 1.0);
    assert_eq!(standing.tagged_state, Some(9), "pistol over gun");

    let sneaking = tick_event(&mut instance, 0.1, "Go");
    assert_eq!(sneaking.tagged_state, Some(3), "sneak over pistol");

    let back = tick_event(&mut instance, 0.1, "Back");
    assert_eq!(
        back.tagged_state,
        Some(9),
        "the sneak tag left with its state"
    );
}

#[test]
fn a_graph_without_an_active_tag_tags_nothing() {
    let mut graph = Graph::new("Behaviors/Plain.hkx");
    let clip = graph.clip("StandClip", "Stand.hkx", "looping");
    let mut instance = instance(&graph.file(clip), &mut clips());
    assert_eq!(tick(&mut instance, 0.1).tagged_state, None);
}

#[test]
fn a_tag_in_a_swapped_in_graph_is_the_graphs_tag() {
    const PISTOL: &str = "Behaviors\\Pistol.hkx";
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    let mut instance = instance(&graph.file(swap), &mut clips());
    assert_eq!(tick(&mut instance, 0.1).tagged_state, None);

    instance
        .swap_graph(
            PISTOL,
            &mut TestBehaviors::default().with(PISTOL, pistol_like()),
            &mut clips(),
        )
        .unwrap();
    assert_eq!(tick(&mut instance, 0.1).tagged_state, Some(9));
}
