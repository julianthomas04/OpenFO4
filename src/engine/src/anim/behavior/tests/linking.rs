use super::*;
use crate::anim::behavior::{Issue, Value};

const CHILD_NAME: &str = "Behaviors\\Child.hkx";

/// A child graph whose events and variables sit at other indices than in the root graph.
fn child_graph() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Child.hkx");
    graph.event("ChildOnly");
    let go = graph.event("Go");
    graph.variable("ChildOnlyFlag", "bool", json!(false));
    graph.variable("Speed", "real", json!(0.0));
    let fast = graph.condition("Speed >= 2");
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let run_clip = graph.clip("RunClip", "Run.hkx", "looping");
    let idle = graph.state("Idle", 0, idle_clip, vec![transition(go, 1)]);
    let walk = graph.state(
        "Walk",
        1,
        walk_clip,
        vec![transition_with(-1, 2, Some(fast), None, &[])],
    );
    let run = graph.state("Run", 2, run_clip, vec![]);
    let machine = graph.machine("ChildMachine", &[idle, walk, run], 0, vec![]);
    graph.file(machine)
}

fn root_graph(reference_name: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    graph.event("Go");
    graph.variable("Speed", "real", json!(0.0));
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("ChildReference"),
        json!({ "behaviorName": reference_name }),
    );
    graph.file(reference)
}

fn clips() -> TestClips {
    TestClips::default()
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
        .with("Walk.hkx", constant_clip("Walk", 1.0, 2.0))
        .with("Run.hkx", constant_clip("Run", 1.0, 3.0))
}

#[test]
fn referenced_graphs_share_events_and_variables_by_name() {
    let mut behaviors = TestBehaviors::default().with(CHILD_NAME, child_graph());
    let behavior = compiled(&root_graph(CHILD_NAME), &mut behaviors);
    assert!(behavior.report().is_empty(), "{:?}", behavior.report());
    assert_eq!(
        behavior.graph_files(),
        ["Behaviors/Root.hkx", "Behaviors/Child.hkx"]
    );
    let mut instance = BehaviorInstance::new(behavior, &mut clips());

    assert_eq!(tick(&mut instance, 0.1).active_state_path, ["Idle"]);
    let walking = tick_event(&mut instance, 0.1, "Go");
    assert_eq!(walking.active_state_path, ["Walk"]);
    assert_eq!(root_x(&walking), 2.0);
    let running = tick_with(&mut instance, 0.1, "Speed", Value::Real(2.0));
    assert_eq!(running.active_state_path, ["Run"]);
}

#[test]
fn an_unresolved_reference_is_reported_and_yields_the_reference_pose() {
    let behavior = compiled(
        &root_graph("Behaviors\\Missing.hkx"),
        &mut TestBehaviors::default(),
    );
    let issues: Vec<_> = behavior
        .report()
        .entries()
        .iter()
        .map(|entry| &entry.issue)
        .collect();
    assert_eq!(
        issues,
        [&Issue::UnresolvedBehavior {
            name: "Behaviors\\Missing.hkx".to_owned()
        }]
    );
    let mut instance = BehaviorInstance::new(behavior, &mut clips());
    assert_eq!(root_x(&tick(&mut instance, 0.1)), REST_X);
}

#[test]
fn a_graph_that_references_itself_is_reported_instead_of_recursing() {
    let root = root_graph("Behaviors\\Root.hkx");
    let mut behaviors = TestBehaviors::default().with("Behaviors\\Root.hkx", root.clone());
    let behavior = compiled(&root, &mut behaviors);
    let entry = &behavior.report().entries()[0];
    assert_eq!(entry.file, "Behaviors/Root.hkx");
    assert_eq!(
        entry.node.as_ref().unwrap().name.as_deref(),
        Some("ChildReference")
    );
    assert_eq!(
        entry.issue,
        Issue::RecursiveBehavior {
            name: "Behaviors\\Root.hkx".to_owned()
        }
    );
}

#[test]
fn each_reference_gets_its_own_graph_instance() {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let first = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("First"),
        json!({ "behaviorName": CHILD_NAME }),
    );
    let second = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("Second"),
        json!({ "behaviorName": CHILD_NAME }),
    );
    let first_child = graph.blender_child(first, 1.0, None);
    let second_child = graph.blender_child(second, 1.0, None);
    let blender = graph.blender("Both", &[first_child, second_child], &[]);
    let mut behaviors = TestBehaviors::default().with(CHILD_NAME, child_graph());
    let behavior = compiled(&graph.file(blender), &mut behaviors);
    assert_eq!(behavior.graph_files().len(), 3);
}
