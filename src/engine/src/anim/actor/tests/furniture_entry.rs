//! The furniture entry rule over graphs that tell it apart: which event it picks, what it refuses by
//! name and which clip the entered state names, and where it agrees with the engine's own swap.

use std::sync::Arc;

use serde_json::{Value as Json, json};

use super::root_graph;
use crate::anim::actor::furniture_entry::{EntryRefusal, entry_of};
use crate::anim::behavior::Issue;
use crate::anim::behavior::SwapBlend;
use crate::anim::behavior::format::{BehaviorFile, PlaybackMode};
use crate::anim::behavior::tests::{
    Graph, TestBehaviors, TestClips, assert_close, compiled, constant_clip, event, instance,
    root_x, skeleton, tick, transition, transition_with,
};
pub(crate) const INSTANT_EVENT: &str = "enterAtOnce";
pub(crate) const BLENDING_EVENT: &str = "enterWithBlend";
const SECOND_INSTANT_EVENT: &str = "enterAtOnceToo";
const DECOY_INSTANT_EVENT: &str = "decoyEnterAtOnce";
const DECOY_BLENDING_EVENT: &str = "decoyEnterWithBlend";
pub(crate) const EXIT_EVENT: &str = "leaveTheFixture";
const BLEND_SECONDS: f32 = 0.5;
const NO_BLEND_SECONDS: f32 = 0.0;
const GLOBAL_AND_SELF_FLAGS: [&str; 2] = [
    "isGlobalWildcard",
    "allowSelfTransitionByTransitionFromAnyState",
];
const START_STATE_ID: i32 = 0;
const LEFT_STATE_ID: i32 = 1;

pub(crate) const INSTANT_AND_BLENDING: [(&str, f32); 2] = [
    (INSTANT_EVENT, NO_BLEND_SECONDS),
    (BLENDING_EVENT, BLEND_SECONDS),
];

#[derive(Clone, Copy)]
pub(crate) enum Wrapper {
    Modifier,
    DynamicTagging,
    StateTagging,
    BoneSwitch,
}

#[derive(Clone, Copy)]
pub(crate) enum Exit {
    Nowhere,
    OnTheEnteredState,
    OnTheOwnersWildcards,
    DeclaredButTakenFromNowhere,
    OnOtherEventsOnly(usize),
}

pub(crate) fn wrap(graph: &mut Graph, wrapper: Wrapper, inner: i32) -> i32 {
    match wrapper {
        Wrapper::Modifier => {
            let raised = graph.event("modifierRaised");
            let modifier = graph.node(
                "BSEventOnDeactivateModifier",
                Some("Modifier"),
                json!({ "enable": true, "event": { "id": raised, "payload": null } }),
            );
            graph.modifier_generator(modifier, inner)
        }
        Wrapper::DynamicTagging => graph.node(
            "DynamicAnimationTaggingGenerator",
            Some("Tagging"),
            json!({ "generator": inner }),
        ),
        Wrapper::StateTagging => graph.node(
            "BSiStateTaggingGenerator",
            Some("StateTag"),
            json!({ "defaultGenerator": inner, "iStateToSetAs": 1, "iPriorityToSetAs": 1 }),
        ),
        Wrapper::BoneSwitch => graph.node(
            "BSBoneSwitchGenerator",
            Some("Switch"),
            json!({ "defaultGenerator": inner, "children": [] }),
        ),
    }
}

pub(crate) fn clip_under(graph: &mut Graph, wrapper: Wrapper, mode: &str) -> i32 {
    let clip = graph.clip("Seated", "Fixture.hkt", mode);
    wrap(graph, wrapper, clip)
}

pub(crate) fn single_play_under_modifier(graph: &mut Graph) -> i32 {
    clip_under(graph, Wrapper::Modifier, "singlePlay")
}

fn unresolved_reference_under_modifier(graph: &mut Graph) -> i32 {
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("Reference"),
        json!({ "behaviorName": r"Behaviors\NoSuchFixture.hkx" }),
    );
    wrap(graph, Wrapper::Modifier, reference)
}

fn several_children(graph: &mut Graph) -> i32 {
    let first = graph.clip("First", "Fixture.hkt", "singlePlay");
    let second = graph.clip("Second", "Fixture.hkt", "singlePlay");
    let first_child = graph.blender_child(first, 0.0, None);
    let second_child = graph.blender_child(second, 1.0, None);
    graph.blender("Mix", &[first_child, second_child], &[])
}

fn entry_wildcard_with_mode(
    graph: &mut Graph,
    event: i32,
    seconds: f32,
    self_transition_mode: &str,
) -> Json {
    let effect = graph.self_transition_effect(seconds, "smooth", "default", self_transition_mode);
    transition_with(
        event,
        START_STATE_ID,
        None,
        Some(effect),
        &GLOBAL_AND_SELF_FLAGS,
    )
}

fn entry_wildcard(graph: &mut Graph, event: &str, seconds: f32) -> Json {
    let event = graph.event(event);
    entry_wildcard_with_mode(graph, event, seconds, "blend")
}

/// A machine whose start state holds `generator`, with the given wildcards and own transitions of
/// the start state, and a second state for any exit to lead to.
fn machine_with(
    graph: &mut Graph,
    generator: i32,
    own_transitions: Vec<Json>,
    wildcards: Vec<Json>,
) -> i32 {
    let left_clip = graph.clip("Left", "Left.hkt", "looping");
    let entered = graph.state("Entered", START_STATE_ID, generator, own_transitions);
    let left = graph.state("Left", LEFT_STATE_ID, left_clip, vec![]);
    graph.machine("Owner", &[entered, left], START_STATE_ID, wildcards)
}

pub(crate) fn owner_machine(
    graph: &mut Graph,
    generator: i32,
    candidates: &[(&str, f32)],
    exit: Exit,
) -> i32 {
    let mut wildcards: Vec<Json> = candidates
        .iter()
        .map(|&(event, seconds)| entry_wildcard(graph, event, seconds))
        .collect();
    let mut own_transitions = Vec::new();
    match exit {
        Exit::Nowhere => {}
        Exit::OnTheEnteredState => {
            let exit_event = graph.event(EXIT_EVENT);
            own_transitions.push(transition(exit_event, LEFT_STATE_ID));
        }
        Exit::OnTheOwnersWildcards => {
            let exit_event = graph.event(EXIT_EVENT);
            wildcards.push(transition_with(
                exit_event,
                LEFT_STATE_ID,
                None,
                None,
                &["isGlobalWildcard"],
            ));
        }
        Exit::DeclaredButTakenFromNowhere => {
            graph.event(EXIT_EVENT);
        }
        Exit::OnOtherEventsOnly(count) => {
            for index in 0..count {
                let other = graph.event(&format!("otherExit{index}"));
                own_transitions.push(transition(other, LEFT_STATE_ID));
            }
        }
    }
    machine_with(graph, generator, own_transitions, wildcards)
}

fn flat(
    leaf: impl FnOnce(&mut Graph) -> i32,
    candidates: &[(&str, f32)],
    exit: Exit,
) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let generator = leaf(&mut graph);
    let owner = owner_machine(&mut graph, generator, candidates, exit);
    graph.file(owner)
}

pub(crate) fn seatable_graph() -> BehaviorFile {
    flat(
        single_play_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    )
}

pub(crate) fn single_play_graph_with_an_exit() -> BehaviorFile {
    flat(
        single_play_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    )
}

pub(crate) fn seatable_graph_whose_clip_plays_at(speed: f32) -> BehaviorFile {
    flat(
        |graph| {
            graph.clip_with_fields(
                "Seated",
                FIXTURE_ANIMATION,
                "singlePlay",
                &json!({ "playbackSpeed": speed }),
            )
        },
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    )
}

pub(crate) fn seatable_graph_whose_clip_has_no_animation() -> BehaviorFile {
    flat(
        |graph| {
            graph.clip_with_fields(
                "Seated",
                FIXTURE_ANIMATION,
                "singlePlay",
                &json!({ "animationName": null }),
            )
        },
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    )
}

/// A looping seat whose entered state takes `exit_event_name`, and nothing else ends it.
pub(crate) fn looping_graph_exiting_on(exit_event_name: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = clip_under(&mut graph, Wrapper::Modifier, "looping");
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let exit = graph.event(exit_event_name);
    let owner = machine_with(
        &mut graph,
        leaf,
        vec![transition(exit, LEFT_STATE_ID)],
        wildcards,
    );
    graph.file(owner)
}

/// A single-play seat whose entered state takes `exit_event_name`.
pub(crate) fn single_play_graph_exiting_on(exit_event_name: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let exit = graph.event(exit_event_name);
    let owner = machine_with(
        &mut graph,
        leaf,
        vec![transition(exit, LEFT_STATE_ID)],
        wildcards,
    );
    graph.file(owner)
}
/// The owner reached from an outer machine's start state through one single-child wrapper; the
/// outer machine's other state holds a decoy owner with candidates of its own.
fn nested_owner_graph() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let wrapped_owner = wrap(&mut graph, Wrapper::Modifier, owner);
    let decoy_leaf = single_play_under_modifier(&mut graph);
    let decoy_candidates = [
        (DECOY_INSTANT_EVENT, NO_BLEND_SECONDS),
        (DECOY_BLENDING_EVENT, BLEND_SECONDS),
    ];
    let decoy = owner_machine(&mut graph, decoy_leaf, &decoy_candidates, Exit::Nowhere);
    let outer_start = graph.state("OuterStart", 0, wrapped_owner, vec![]);
    let outer_other = graph.state("OuterOther", 1, decoy, vec![]);
    let outer = graph.machine("Outer", &[outer_start, outer_other], 0, vec![]);
    graph.file(outer)
}

fn picked(file: &BehaviorFile) -> Result<String, EntryRefusal> {
    picked_resolving(file, &mut TestBehaviors::default())
}

/// What `picked` says when the engine resolves behaviour references through `behaviors`.
fn picked_resolving(
    file: &BehaviorFile,
    behaviors: &mut TestBehaviors,
) -> Result<String, EntryRefusal> {
    entry_of(file, EXIT_EVENT, &skeleton(), behaviors).map(|entry| entry.event.to_string())
}

fn refusal_of(file: &BehaviorFile) -> EntryRefusal {
    picked(file).expect_err("the graph was admitted")
}

fn refusal_of_resolving(file: &BehaviorFile, behaviors: &mut TestBehaviors) -> EntryRefusal {
    picked_resolving(file, behaviors).expect_err("the graph was admitted")
}

fn file_with_field(graph: &Graph, root: i32, node: i32, field: &str, value: Json) -> BehaviorFile {
    let mut json = graph.json(root);
    json["nodes"][node as usize]["fields"][field] = value;
    serde_json::from_value(json).unwrap()
}

#[test]
fn a_flat_graph_with_two_wildcards_picks_the_zero_duration_one_whatever_their_order() {
    let blending_first = [
        (BLENDING_EVENT, BLEND_SECONDS),
        (INSTANT_EVENT, NO_BLEND_SECONDS),
    ];

    for candidates in [INSTANT_AND_BLENDING, blending_first] {
        let file = flat(single_play_under_modifier, &candidates, Exit::Nowhere);

        assert_eq!(picked(&file).unwrap(), INSTANT_EVENT, "{candidates:?}");
    }
}

#[test]
fn an_owner_nested_through_a_start_state_and_a_single_child_wrapper_is_found_by_the_engines_descent()
 {
    let file = nested_owner_graph();

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn all_blending_candidates_are_refused_as_no_instant_candidate() {
    let candidates = [
        (BLENDING_EVENT, BLEND_SECONDS),
        (SECOND_INSTANT_EVENT, BLEND_SECONDS * 2.0),
    ];
    let file = flat(single_play_under_modifier, &candidates, Exit::Nowhere);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::NoInstantCandidate
    ));
}

#[test]
fn two_zero_duration_candidates_are_refused_naming_both() {
    let candidates = [
        (INSTANT_EVENT, NO_BLEND_SECONDS),
        (SECOND_INSTANT_EVENT, NO_BLEND_SECONDS),
        (BLENDING_EVENT, BLEND_SECONDS),
    ];
    let file = flat(single_play_under_modifier, &candidates, Exit::Nowhere);

    let EntryRefusal::SeveralInstantCandidates { events } = refusal_of(&file) else {
        panic!("not refused as several instant candidates");
    };
    let named: Vec<&str> = events.iter().map(AsRef::<str>::as_ref).collect();
    assert!(
        named.contains(&INSTANT_EVENT) && named.contains(&SECOND_INSTANT_EVENT),
        "{named:?}"
    );
    assert!(!named.contains(&BLENDING_EVENT), "{named:?}");
}

#[test]
fn a_descent_ending_at_a_node_with_several_children_is_refused_as_no_owning_machine() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let mix = several_children(&mut graph);
    let file = graph.file(mix);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::NoOwningMachine { .. }
    ));
}

#[test]
fn a_start_state_chosen_by_a_mode_other_than_the_default_is_refused_as_from_selector() {
    for mode in ["random", "sync", "chooser"] {
        let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
        let leaf = single_play_under_modifier(&mut graph);
        let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
        let file = file_with_field(&graph, owner, owner, "startStateMode", json!(mode));

        assert!(
            matches!(refusal_of(&file), EntryRefusal::StartStateFromSelector),
            "{mode}"
        );
    }
}

#[test]
fn a_start_state_chosen_by_a_selector_node_is_refused_as_from_selector() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let file = file_with_field(&graph, owner, owner, "startStateIdSelector", json!(leaf));

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::StartStateFromSelector
    ));
}

#[test]
fn a_start_state_id_that_names_no_state_is_refused_as_unknown() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let file = file_with_field(&graph, owner, owner, "startStateId", json!(7));

    assert!(matches!(refusal_of(&file), EntryRefusal::StartStateUnknown));
}

#[test]
fn a_start_state_read_from_a_sync_variable_the_graph_declares_is_admitted_as_the_engine_resolves_it()
 {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let start_variable = graph.variable("madeUpStart", "int32", json!(START_STATE_ID));
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let mut json = graph.json(owner);
    let fields = &mut json["nodes"][owner as usize]["fields"];
    fields["startStateMode"] = json!("sync");
    fields["syncVariableIndex"] = json!(start_variable);
    fields["startStateId"] = json!(LEFT_STATE_ID);
    let file: BehaviorFile = serde_json::from_value(json).unwrap();

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}
fn malformed_candidate_graph(
    break_candidate: impl FnOnce(&mut Graph, i32, i32) -> Json,
) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let effect = graph.self_transition_effect(NO_BLEND_SECONDS, "smooth", "default", "blend");
    let broken = break_candidate(&mut graph, instant, effect);
    let owner = machine_with(&mut graph, leaf, vec![], vec![broken]);
    graph.file(owner)
}

fn malformed_what(file: &BehaviorFile) -> String {
    let EntryRefusal::MalformedCandidate { what } = refusal_of(file) else {
        panic!("not refused as a malformed candidate");
    };
    what.to_string()
}

fn event_outside_the_list(_graph: &mut Graph, _event: i32, effect: i32) -> Json {
    transition_with(
        99,
        START_STATE_ID,
        None,
        Some(effect),
        &GLOBAL_AND_SELF_FLAGS,
    )
}

fn without_an_effect(_graph: &mut Graph, event: i32, _effect: i32) -> Json {
    transition_with(event, START_STATE_ID, None, None, &GLOBAL_AND_SELF_FLAGS)
}

fn with_an_effect_that_does_not_blend(graph: &mut Graph, event: i32, _effect: i32) -> Json {
    let not_an_effect = graph.condition("madeUpGauge >= 2");
    transition_with(
        event,
        START_STATE_ID,
        None,
        Some(not_an_effect),
        &GLOBAL_AND_SELF_FLAGS,
    )
}

#[test]
fn a_candidate_whose_event_id_is_outside_the_events_list_is_malformed() {
    let file = malformed_candidate_graph(event_outside_the_list);

    assert_ne!(malformed_what(&file), "");
}

#[test]
fn a_candidate_without_an_effect_node_is_malformed() {
    let file = malformed_candidate_graph(without_an_effect);

    assert_ne!(malformed_what(&file), "");
}

#[test]
fn a_candidate_whose_effect_is_not_a_blending_transition_effect_is_malformed() {
    let file = malformed_candidate_graph(with_an_effect_that_does_not_blend);

    assert_ne!(malformed_what(&file), "");
}

#[test]
fn the_three_malformed_candidate_cases_are_told_apart_by_what() {
    let whats = [
        malformed_what(&malformed_candidate_graph(event_outside_the_list)),
        malformed_what(&malformed_candidate_graph(without_an_effect)),
        malformed_what(&malformed_candidate_graph(
            with_an_effect_that_does_not_blend,
        )),
    ];

    assert_ne!(whats[0], whats[1]);
    assert_ne!(whats[1], whats[2]);
    assert_ne!(whats[0], whats[2]);
}

#[test]
fn a_candidate_the_start_state_also_takes_as_its_own_transition_is_shadowed_and_not_picked() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(
        &mut graph,
        leaf,
        vec![transition(instant, LEFT_STATE_ID)],
        wildcards,
    );
    let file = graph.file(owner);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::NoInstantCandidate
    ));
}

#[test]
fn a_wildcard_that_is_not_global_unconditioned_self_flagged_and_aimed_at_the_start_state_is_no_candidate()
 {
    type Spoil = fn(&mut Graph, i32, i32) -> Json;
    let local_only: Spoil = |_, event, effect| {
        transition_with(
            event,
            START_STATE_ID,
            None,
            Some(effect),
            &[
                "isLocalWildcard",
                "allowSelfTransitionByTransitionFromAnyState",
            ],
        )
    };
    let without_the_self_flag: Spoil = |_, event, effect| {
        transition_with(
            event,
            START_STATE_ID,
            None,
            Some(effect),
            &["isGlobalWildcard"],
        )
    };
    let conditioned: Spoil = |graph, event, effect| {
        let condition = graph.condition("madeUpGauge >= 2");
        transition_with(
            event,
            START_STATE_ID,
            Some(condition),
            Some(effect),
            &GLOBAL_AND_SELF_FLAGS,
        )
    };
    let aimed_elsewhere: Spoil = |_, event, effect| {
        transition_with(
            event,
            LEFT_STATE_ID,
            None,
            Some(effect),
            &GLOBAL_AND_SELF_FLAGS,
        )
    };

    for (name, spoil) in [
        ("local", local_only),
        ("no self flag", without_the_self_flag),
        ("conditioned", conditioned),
        ("aimed at another state", aimed_elsewhere),
    ] {
        let file = malformed_candidate_graph(spoil);

        assert!(
            matches!(refusal_of(&file), EntryRefusal::NoOwningMachine { .. }),
            "{name}"
        );
    }
}

fn pod_shaped_graph(instant_mode: &str, blending_mode: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = unresolved_reference_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let blending = graph.event(BLENDING_EVENT);
    let wildcards = vec![
        entry_wildcard_with_mode(&mut graph, blending, BLEND_SECONDS, blending_mode),
        entry_wildcard_with_mode(&mut graph, instant, NO_BLEND_SECONDS, instant_mode),
    ];
    let exit = graph.event(EXIT_EVENT);
    let owner = machine_with(
        &mut graph,
        leaf,
        vec![transition(exit, LEFT_STATE_ID)],
        wildcards,
    );
    let outer_start = graph.state("OuterStart", 0, owner, vec![]);
    let outer = graph.machine("Outer", &[outer_start], 0, vec![]);
    graph.file(outer)
}

#[test]
fn a_pod_shaped_pair_that_differs_by_self_transition_mode_as_well_still_picks_by_duration() {
    for (instant_mode, blending_mode) in [("reset", "blend"), ("blend", "reset")] {
        let file = pod_shaped_graph(instant_mode, blending_mode);

        assert_eq!(
            picked(&file).unwrap(),
            INSTANT_EVENT,
            "{instant_mode} against {blending_mode}"
        );
    }
}

#[test]
fn the_instant_pick_on_a_graph_shaped_like_the_pod_equals_the_zero_duration_candidate() {
    let file = pod_shaped_graph("blend", "blend");

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_single_play_clip_under_a_modifier_generator_with_no_exit_seats() {
    let file = seatable_graph();

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_single_play_clip_under_each_single_child_wrapper_the_engines_inner_passes_through_seats() {
    for (name, wrapper) in [
        ("modifier generator", Wrapper::Modifier),
        ("dynamic tagging", Wrapper::DynamicTagging),
        ("state tagging", Wrapper::StateTagging),
        ("bone switch default", Wrapper::BoneSwitch),
    ] {
        let file = flat(
            |graph| clip_under(graph, wrapper, "singlePlay"),
            &INSTANT_AND_BLENDING,
            Exit::Nowhere,
        );

        assert_eq!(picked(&file).unwrap(), INSTANT_EVENT, "{name}");
    }
}

#[test]
fn a_looping_clip_with_no_exit_is_refused_as_never_ending() {
    for (mode, expected) in [
        ("looping", PlaybackMode::Looping),
        ("userControlled", PlaybackMode::UserControlled),
        ("pingPong", PlaybackMode::PingPong),
    ] {
        let file = flat(
            |graph| clip_under(graph, Wrapper::Modifier, mode),
            &INSTANT_AND_BLENDING,
            Exit::Nowhere,
        );

        let EntryRefusal::EntryNeverEnds { generator_mode } = refusal_of(&file) else {
            panic!("{mode}: not refused as never ending");
        };
        assert_eq!(generator_mode, expected, "{mode}");
    }
}

#[test]
fn a_looping_clip_with_the_engines_exit_event_seats() {
    let file = flat(
        |graph| clip_under(graph, Wrapper::Modifier, "looping"),
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn an_unresolved_behaviour_reference_under_a_modifier_generator_with_the_engines_exit_seats() {
    let file = flat(
        unresolved_reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn an_unresolved_behaviour_reference_without_an_exit_is_refused_as_not_a_clip_naming_the_class() {
    let file = flat(
        unresolved_reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );

    let EntryRefusal::EntryLeafNotAClip { class } = refusal_of(&file) else {
        panic!("not refused as a leaf that is not a clip");
    };
    assert!(class.contains("BehaviorReference"), "{class}");
}

#[test]
fn an_unresolved_behaviour_reference_ends_the_walk_so_it_needs_the_exit_to_seat() {
    let without = flat(
        unresolved_reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );
    let with_it = flat(
        unresolved_reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );

    assert!(matches!(
        refusal_of(&without),
        EntryRefusal::EntryLeafNotAClip { .. }
    ));
    assert_eq!(picked(&with_it).unwrap(), INSTANT_EVENT);
}

const REFERENCED_GRAPH: &str = r"Behaviors\Referenced.hkx";

fn reference_under_modifier(graph: &mut Graph) -> i32 {
    reference_under_modifier_named(graph, REFERENCED_GRAPH)
}

fn reference_under_modifier_named(graph: &mut Graph, name: &str) -> i32 {
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("Reference"),
        json!({ "behaviorName": name }),
    );
    wrap(graph, Wrapper::Modifier, reference)
}

fn referenced_graph_playing(mode: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Referenced.hkx");
    let clip = clip_under(&mut graph, Wrapper::Modifier, mode);
    graph.file(clip)
}

fn behaviors_resolving_the_reference_to_a_clip_playing(mode: &str) -> TestBehaviors {
    TestBehaviors::default().with(REFERENCED_GRAPH, referenced_graph_playing(mode))
}

#[test]
fn a_resolved_behaviour_reference_to_a_single_play_clip_is_followed_so_it_seats_without_an_exit() {
    let file = flat(
        reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );
    let mut behaviors = behaviors_resolving_the_reference_to_a_clip_playing("singlePlay");

    assert_eq!(
        picked_resolving(&file, &mut behaviors).unwrap(),
        INSTANT_EVENT
    );
}

#[test]
fn a_resolved_behaviour_reference_to_a_looping_clip_is_followed_so_it_is_refused_without_an_exit() {
    let file = flat(
        reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );
    let mut behaviors = behaviors_resolving_the_reference_to_a_clip_playing("looping");

    let refusal = refusal_of_resolving(&file, &mut behaviors);

    assert!(
        matches!(
            refusal,
            EntryRefusal::EntryNeverEnds {
                generator_mode: PlaybackMode::Looping
            }
        ),
        "{refusal:?}"
    );
}

#[test]
fn a_resolved_behaviour_reference_to_a_looping_clip_seats_with_the_engines_exit() {
    let file = flat(
        reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );
    let mut behaviors = behaviors_resolving_the_reference_to_a_clip_playing("looping");

    assert_eq!(
        picked_resolving(&file, &mut behaviors).unwrap(),
        INSTANT_EVENT
    );
}

#[test]
fn a_behaviour_reference_back_to_the_graph_being_compiled_ends_the_walk_so_it_is_refused_without_an_exit()
 {
    const ROOT_NAME: &str = "Behaviors/MadeUpFixture.hkx";
    let file = flat(
        |graph| reference_under_modifier_named(graph, ROOT_NAME),
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );
    let mut looped_back = Graph::new(ROOT_NAME);
    let clip = clip_under(&mut looped_back, Wrapper::Modifier, "singlePlay");
    let mut behaviors = TestBehaviors::default().with(ROOT_NAME, looped_back.file(clip));

    let EntryRefusal::EntryLeafNotAClip { class } = refusal_of_resolving(&file, &mut behaviors)
    else {
        panic!("not refused as a leaf that is not a clip");
    };
    assert!(class.contains("BehaviorReference"), "{class}");
}

#[test]
fn a_behaviour_reference_to_a_graph_the_compiler_refuses_ends_the_walk_so_it_is_refused_without_an_exit()
 {
    let file = flat(
        reference_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::Nowhere,
    );
    let mut referenced = Graph::new("Behaviors/Referenced.hkx");
    let clip = clip_under(&mut referenced, Wrapper::Modifier, "singlePlay");
    let mut json = referenced.json(clip);
    json["root"] = json!(NO_SUCH_NODE);
    let broken: BehaviorFile = serde_json::from_value(json).unwrap();
    let mut behaviors = TestBehaviors::default().with(REFERENCED_GRAPH, broken);

    let EntryRefusal::EntryLeafNotAClip { class } = refusal_of_resolving(&file, &mut behaviors)
    else {
        panic!("not refused as a leaf that is not a clip");
    };
    assert!(class.contains("BehaviorReference"), "{class}");
}

const NO_SUCH_NODE: i32 = 999;

#[test]
fn a_graph_that_does_not_compile_is_refused_naming_the_compile_error() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let mut json = graph.json(owner);
    json["root"] = json!(NO_SUCH_NODE);
    let file: BehaviorFile = serde_json::from_value(json).unwrap();

    let refusal = refusal_of(&file);

    assert!(
        matches!(refusal, EntryRefusal::GraphDoesNotCompile { .. }),
        "{refusal:?}"
    );
}
#[test]
fn an_exit_that_the_owning_machine_takes_as_a_wildcard_counts_like_the_states_own() {
    let file = flat(
        |graph| clip_under(graph, Wrapper::Modifier, "looping"),
        &INSTANT_AND_BLENDING,
        Exit::OnTheOwnersWildcards,
    );

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_state_with_many_exit_transitions_on_other_events_is_refused_when_the_engines_event_is_not_among_them()
 {
    let file = flat(
        |graph| clip_under(graph, Wrapper::Modifier, "looping"),
        &INSTANT_AND_BLENDING,
        Exit::OnOtherEventsOnly(5),
    );

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::EntryNeverEnds { .. }
    ));
}

#[test]
fn an_exit_event_that_is_declared_but_taken_by_no_transition_from_the_entered_state_does_not_admit()
{
    let file = flat(
        |graph| clip_under(graph, Wrapper::Modifier, "looping"),
        &INSTANT_AND_BLENDING,
        Exit::DeclaredButTakenFromNowhere,
    );

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::EntryNeverEnds { .. }
    ));
}

#[test]
fn a_node_with_several_children_is_refused_not_a_clip_when_it_is_the_entered_generator() {
    let file = flat(several_children, &INSTANT_AND_BLENDING, Exit::Nowhere);

    let EntryRefusal::EntryLeafNotAClip { class } = refusal_of(&file) else {
        panic!("not refused as a leaf that is not a clip");
    };
    assert!(class.contains("Blender"), "{class}");
}

#[test]
fn the_exit_check_runs_before_the_class_check_so_a_leaf_that_is_no_clip_still_seats_with_the_exit()
{
    let file = flat(
        several_children,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

const STRAY_EVENT: &str = "strayEnter";
const NEITHER_FLAG: [&str; 0] = [];
const SELF_FLAG_ONLY: [&str; 1] = ["allowSelfTransitionByTransitionFromAnyState"];
const LOCAL_FLAG_ONLY: [&str; 1] = ["isLocalWildcard"];

/// Whether `refusal` is the one for a wildcard that carries neither wildcard flag.
fn is_the_refusal_of_a_wildcard_with_neither_flag(refusal: &EntryRefusal) -> bool {
    matches!(refusal, EntryRefusal::WildcardWithoutGlobalFlag)
}

/// A zero-duration wildcard aimed at the start state, as a candidate would be, carrying `flags`.
fn stray_wildcard(graph: &mut Graph, flags: &[&str]) -> Json {
    let event = graph.event(STRAY_EVENT);
    let effect = graph.self_transition_effect(NO_BLEND_SECONDS, "smooth", "default", "blend");
    transition_with(event, START_STATE_ID, None, Some(effect), flags)
}

/// The two flagged entry candidates of every other graph here, and one more wildcard carrying
/// `stray_flags`.
fn machine_beside_the_flagged_candidates(stray_flags: &[&str]) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let mut wildcards: Vec<Json> = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    wildcards.push(stray_wildcard(&mut graph, stray_flags));
    let owner = machine_with(&mut graph, leaf, vec![], wildcards);
    graph.file(owner)
}

/// A machine the rule refuses whole: used by the log test of the refusal's warn.
pub(crate) fn machine_with_a_neither_flag_wildcard() -> BehaviorFile {
    machine_beside_the_flagged_candidates(&NEITHER_FLAG)
}
#[test]
fn a_machine_with_a_flagged_candidate_and_a_wildcard_carrying_neither_flag_is_refused_by_name() {
    for (name, flags) in [
        ("no flag at all", &NEITHER_FLAG[..]),
        ("the self flag only", &SELF_FLAG_ONLY[..]),
    ] {
        let file = machine_beside_the_flagged_candidates(flags);

        let refusal = refusal_of(&file);

        assert!(
            is_the_refusal_of_a_wildcard_with_neither_flag(&refusal),
            "{name}: {refusal:?}"
        );
    }
}

#[test]
fn a_machine_with_only_a_wildcard_carrying_neither_flag_is_refused_by_the_same_name() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let stray = stray_wildcard(&mut graph, &NEITHER_FLAG);
    let owner = machine_with(&mut graph, leaf, vec![], vec![stray]);
    let file = graph.file(owner);

    let refusal = refusal_of(&file);

    assert!(
        is_the_refusal_of_a_wildcard_with_neither_flag(&refusal),
        "{refusal:?}"
    );
}

#[test]
fn the_wildcard_carrying_neither_flag_refuses_the_entry_whatever_the_order_of_the_wildcards() {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let stray = stray_wildcard(&mut graph, &NEITHER_FLAG);
    let mut wildcards = vec![stray];
    wildcards.extend(
        INSTANT_AND_BLENDING
            .iter()
            .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds)),
    );
    let owner = machine_with(&mut graph, leaf, vec![], wildcards);
    let file = graph.file(owner);

    let refusal = refusal_of(&file);

    assert!(
        is_the_refusal_of_a_wildcard_with_neither_flag(&refusal),
        "{refusal:?}"
    );
}

/// The same machine as `machine_beside_the_flagged_candidates`, the stray declared before the candidates.
fn machine_with_the_stray_first(stray_flags: &[&str]) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let mut wildcards = vec![stray_wildcard(&mut graph, stray_flags)];
    wildcards.extend(
        INSTANT_AND_BLENDING
            .iter()
            .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds)),
    );
    let owner = machine_with(&mut graph, leaf, vec![], wildcards);
    graph.file(owner)
}

fn local_flagged_wildcard_in_either_order() -> [(&'static str, BehaviorFile); 2] {
    [
        (
            "local last",
            machine_beside_the_flagged_candidates(&LOCAL_FLAG_ONLY),
        ),
        (
            "local first",
            machine_with_the_stray_first(&LOCAL_FLAG_ONLY),
        ),
    ]
}

#[test]
fn a_local_flagged_wildcard_beside_the_flagged_candidate_is_passed_over_and_the_candidate_seats() {
    for (order, file) in local_flagged_wildcard_in_either_order() {
        assert_eq!(picked(&file).unwrap(), INSTANT_EVENT, "{order}");
    }
}

const DEEP_BLEND_SECONDS: f32 = 2.0;

/// A wildcard carrying no flag that is NOT shaped like an entry candidate: aimed at another state
/// without an effect; conditioned; and blending instead of instant.
fn strays_that_are_no_candidate_shape(graph: &mut Graph) -> Vec<(&'static str, Json)> {
    let event = graph.event(STRAY_EVENT);
    let blend = graph.self_transition_effect(DEEP_BLEND_SECONDS, "smooth", "default", "blend");
    let condition = graph.condition("madeUpGauge >= 2");
    vec![
        (
            "aimed at another state, no effect",
            transition_with(event, LEFT_STATE_ID, None, None, &NEITHER_FLAG),
        ),
        (
            "conditioned",
            transition_with(event, START_STATE_ID, Some(condition), None, &NEITHER_FLAG),
        ),
        (
            "blending",
            transition_with(event, START_STATE_ID, None, Some(blend), &NEITHER_FLAG),
        ),
    ]
}

#[test]
fn a_wildcard_carrying_neither_flag_refuses_the_entry_even_when_it_is_shaped_unlike_a_candidate() {
    for index in 0..3 {
        let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
        let leaf = single_play_under_modifier(&mut graph);
        let mut wildcards: Vec<Json> = INSTANT_AND_BLENDING
            .iter()
            .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
            .collect();
        let (name, stray) = strays_that_are_no_candidate_shape(&mut graph).swap_remove(index);
        wildcards.push(stray);
        let owner = machine_with(&mut graph, leaf, vec![], wildcards);
        let file = graph.file(owner);

        let refusal = refusal_of(&file);

        assert!(
            is_the_refusal_of_a_wildcard_with_neither_flag(&refusal),
            "{name}: {refusal:?}"
        );
    }
}

#[test]
fn a_wildcard_carrying_neither_flag_in_a_machine_the_rule_does_not_examine_leaves_the_entry_alone()
{
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let wrapped_owner = wrap(&mut graph, Wrapper::Modifier, owner);
    let decoy_leaf = single_play_under_modifier(&mut graph);
    let decoy_candidates = [
        (DECOY_INSTANT_EVENT, NO_BLEND_SECONDS),
        (DECOY_BLENDING_EVENT, BLEND_SECONDS),
    ];
    let mut decoy_wildcards: Vec<Json> = decoy_candidates
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    decoy_wildcards.push(stray_wildcard(&mut graph, &NEITHER_FLAG));
    let decoy = machine_with(&mut graph, decoy_leaf, vec![], decoy_wildcards);
    let outer_start = graph.state("OuterStart", 0, wrapped_owner, vec![]);
    let outer_other = graph.state("OuterOther", 1, decoy, vec![]);
    let outer = graph.machine("Outer", &[outer_start, outer_other], 0, vec![]);
    let file = graph.file(outer);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

const LOCAL_AND_SELF_FLAGS: [&str; 2] = [
    "isLocalWildcard",
    "allowSelfTransitionByTransitionFromAnyState",
];

fn is_the_refusal_of_a_local_only_wildcard_on_the_entry_event(refusal: &EntryRefusal) -> bool {
    matches!(refusal, EntryRefusal::LocalOnlyWildcardOnEntryEvent)
}

/// A zero-duration wildcard aimed at the start state on the entry event itself, carrying `flags`.
fn wildcard_on_the_entry_event(graph: &mut Graph, flags: &[&str]) -> Json {
    let event = graph.event(INSTANT_EVENT);
    let effect = graph.self_transition_effect(NO_BLEND_SECONDS, "smooth", "default", "blend");
    transition_with(event, START_STATE_ID, None, Some(effect), flags)
}

/// The two flagged candidates of every other graph here and one more wildcard on the entry event,
/// declared before them or after them.
fn machine_with_a_wildcard_on_the_entry_event(
    flags: &[&str],
    declared_first: bool,
) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/MadeUpFixture.hkx");
    let leaf = single_play_under_modifier(&mut graph);
    let on_the_entry_event = wildcard_on_the_entry_event(&mut graph, flags);
    let mut wildcards: Vec<Json> = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    if declared_first {
        wildcards.insert(0, on_the_entry_event);
    } else {
        wildcards.push(on_the_entry_event);
    }
    let owner = machine_with(&mut graph, leaf, vec![], wildcards);
    graph.file(owner)
}

/// The entry event reaches a graph swapped in a moment before (`runtime/swap.rs:320-345`,
/// `instance.rs:255-257`), so every machine on the path is in its start state: the state the
/// engine's self rule judges the wildcard from (`runtime/state_machine.rs:240-241`).
#[test]
fn a_local_only_wildcard_on_the_entry_event_refuses_the_entry_by_name_in_either_order() {
    for (order, declared_first) in [("local first", true), ("local last", false)] {
        let file =
            machine_with_a_wildcard_on_the_entry_event(&LOCAL_AND_SELF_FLAGS, declared_first);

        let outcome = picked(&file);

        assert!(
            matches!(
                &outcome,
                Err(refusal) if is_the_refusal_of_a_local_only_wildcard_on_the_entry_event(refusal)
            ),
            "{order}: {outcome:?}"
        );
    }
}

/// Aimed at the start state without the self flag, the wildcard is dropped while the machine is
/// in that state, and the machine is in it when the entry event arrives (see the test above), so
/// the engine never takes it on the entry.
#[test]
fn a_local_only_wildcard_on_the_entry_event_that_the_engine_drops_from_the_entered_state_does_not_refuse()
 {
    for (order, declared_first) in [("local first", true), ("local last", false)] {
        let file = machine_with_a_wildcard_on_the_entry_event(&LOCAL_FLAG_ONLY, declared_first);

        assert_eq!(picked(&file).unwrap(), INSTANT_EVENT, "{order}");
    }
}
const FIRST_GRAPH: &str = r"Behaviors\First.hkx";
const FIXTURE_GRAPH: &str = r"Behaviors\Fixture.hkx";
const FIRST_POSE_X: f32 = 2.0;
const FIXTURE_POSE_X: f32 = 3.0;
const LEFT_POSE_X: f32 = 4.0;
const ENGINE_TICK_SECONDS: f32 = 0.1;
const MADE_UP_FILE: &str = "Behaviors/MadeUpFixture.hkx";
const FIXTURE_ANIMATION: &str = "Fixture.hkt";
const GLOBAL_SELF_AND_DISABLED: [&str; 3] = [
    "isGlobalWildcard",
    "allowSelfTransitionByTransitionFromAnyState",
    "disabled",
];
const DISABLED_ONLY: [&str; 1] = ["disabled"];
const DISABLE_CONDITION: [&str; 1] = ["disableCondition"];
const MISSING_STATE_ID: i32 = 7;
const CONDITION_VARIABLE: &str = "madeUpGauge";
const CONDITION: &str = "madeUpGauge >= 2";

/// The smooth blend curve of a transition effect at fraction `t` of its duration.
fn smoothstep(t: f32) -> f32 {
    3.0 * t * t - 2.0 * t * t * t
}
fn first_graph() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/First.hkx");
    let clip = graph.clip("FirstClip", "First.hkt", "looping");
    graph.file(clip)
}

fn fixture_clips() -> TestClips {
    TestClips::default()
        .with("First.hkt", constant_clip("First", 1.0, FIRST_POSE_X))
        .with(
            FIXTURE_ANIMATION,
            constant_clip("Fixture", 1.0, FIXTURE_POSE_X),
        )
        .with("Left.hkt", constant_clip("Left", 1.0, LEFT_POSE_X))
}

/// The root x of `ticks` ticks after `file` is swapped in over a running graph and entered by
/// `entry_event`, in the order the animator does it.
fn root_poses_after_a_swap_entered_by(
    file: BehaviorFile,
    entry_event: &str,
    ticks: usize,
) -> Vec<f32> {
    let mut clips = fixture_clips();
    let mut behaviors = TestBehaviors::default()
        .with(FIRST_GRAPH, first_graph())
        .with(FIXTURE_GRAPH, file);
    let mut instance = instance(&root_graph(), &mut clips);
    instance
        .swap_graph(FIRST_GRAPH, &mut behaviors, &mut clips)
        .unwrap();
    tick(&mut instance, ENGINE_TICK_SECONDS);
    instance
        .swap_graph_blending(
            FIXTURE_GRAPH,
            &mut behaviors,
            &mut clips,
            SwapBlend::EntryTransition(entry_event),
        )
        .unwrap();
    let entry = event(&instance, entry_event);
    instance.raise_after_advance(entry);
    (0..ticks)
        .map(|_| root_x(&tick(&mut instance, ENGINE_TICK_SECONDS)))
        .collect()
}

fn the_replaced_pose_still_shows_in_the_entry_tick(file: BehaviorFile, entry_event: &str) -> bool {
    let poses = root_poses_after_a_swap_entered_by(file, entry_event, 1);
    (poses[0] - FIRST_POSE_X).abs() < 1e-4
}

/// Whether the running `file` is in a state it leaves on `name`, as the engine asks it.
fn the_running_graph_takes(file: &BehaviorFile, name: &str) -> bool {
    let mut clips = fixture_clips();
    let mut instance = instance(file, &mut clips);
    tick(&mut instance, ENGINE_TICK_SECONDS);
    instance
        .names()
        .event_id(name)
        .is_some_and(|id| instance.in_state_left_on(id))
}

fn looping_under_modifier(graph: &mut Graph) -> i32 {
    clip_under(graph, Wrapper::Modifier, "looping")
}

#[test]
fn a_swap_entered_by_an_event_whose_transition_lasts_zero_seconds_switches_at_once() {
    let poses = root_poses_after_a_swap_entered_by(seatable_graph(), INSTANT_EVENT, 1);

    assert_close(poses[0], FIXTURE_POSE_X);
}

#[test]
fn a_swap_entered_by_the_other_event_of_the_same_graph_still_fades_from_the_replaced_pose() {
    let poses = root_poses_after_a_swap_entered_by(seatable_graph(), BLENDING_EVENT, 2);

    assert_close(poses[0], FIRST_POSE_X);
    assert_close(
        poses[1],
        FIRST_POSE_X
            + (FIXTURE_POSE_X - FIRST_POSE_X) * smoothstep(ENGINE_TICK_SECONDS / BLEND_SECONDS),
    );
}

fn graph_whose_start_state_also_takes_the_instant_event_with_a_blend() -> BehaviorFile {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let own_blend = graph.self_transition_effect(BLEND_SECONDS, "smooth", "default", "blend");
    let own = transition_with(instant, START_STATE_ID, None, Some(own_blend), &[]);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![own], wildcards);
    graph.file(owner)
}

#[test]
fn the_rule_refuses_a_candidate_shadowed_by_an_own_transition_with_a_blend() {
    let shadowed = graph_whose_start_state_also_takes_the_instant_event_with_a_blend();

    let refusal = refusal_of(&shadowed);

    assert!(
        matches!(refusal, EntryRefusal::NoInstantCandidate),
        "{refusal:?}"
    );
}

#[test]
fn the_engine_blends_in_when_the_own_transition_shadows_the_instant_candidate() {
    let still_shows_the_replaced_pose = the_replaced_pose_still_shows_in_the_entry_tick(
        graph_whose_start_state_also_takes_the_instant_event_with_a_blend(),
        INSTANT_EVENT,
    );

    assert!(still_shows_the_replaced_pose);
}

// An agreement test by design: the rule and the engine are asked the same question per case.
#[test]
fn the_rule_and_the_engine_agree_for_each_placement_of_the_exit_whether_the_entered_state_takes_it()
{
    for (name, exit, engine_takes) in [
        ("own transition", Exit::OnTheEnteredState, true),
        ("owner wildcard", Exit::OnTheOwnersWildcards, true),
        (
            "declared, taken from nowhere",
            Exit::DeclaredButTakenFromNowhere,
            false,
        ),
        ("other events only", Exit::OnOtherEventsOnly(3), false),
    ] {
        let file = flat(looping_under_modifier, &INSTANT_AND_BLENDING, exit);

        assert_eq!(
            the_running_graph_takes(&file, EXIT_EVENT),
            engine_takes,
            "{name}: engine"
        );
        assert_eq!(picked(&file).is_ok(), engine_takes, "{name}: rule");
    }
}

/// The compile report of `file` holds nothing about the `CONDITION` node: an expression the compile
/// did not support would leave the tests that rest on it passing for the wrong reason.
fn assert_the_condition_compiled_without_an_issue(file: &BehaviorFile) {
    let behavior = compiled(file, &mut TestBehaviors::default());

    let about_the_condition: Vec<String> = behavior
        .report()
        .entries()
        .iter()
        .filter(|entry| {
            matches!(&entry.issue, Issue::Expression { expression, .. } if expression == CONDITION)
                || entry
                    .node
                    .as_ref()
                    .is_some_and(|node| node.class == "hkbExpressionCondition")
        })
        .map(ToString::to_string)
        .collect();

    assert!(about_the_condition.is_empty(), "{about_the_condition:?}");
}
fn looping_graph_whose_only_exit_carries_a_condition() -> BehaviorFile {
    let mut graph = Graph::new(MADE_UP_FILE);
    graph.variable(CONDITION_VARIABLE, "int32", json!(0));
    let leaf = looping_under_modifier(&mut graph);
    let exit = graph.event(EXIT_EVENT);
    let condition = graph.condition(CONDITION);
    let own = transition_with(exit, LEFT_STATE_ID, Some(condition), None, &[]);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![own], wildcards);
    graph.file(owner)
}

// Rule (B) needs an exit without a condition: the engine takes a conditioned transition only when
// its condition passes.
#[test]
fn a_conditioned_exit_transition_is_no_exit_and_the_entry_is_refused_naming_it() {
    let file = looping_graph_whose_only_exit_carries_a_condition();
    assert_the_condition_compiled_without_an_issue(&file);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::EntryNeverEnds { .. }
    ));
}

#[test]
fn an_exit_transition_with_the_disable_condition_flag_counts_as_an_exit() {
    let mut graph = Graph::new(MADE_UP_FILE);
    graph.variable(CONDITION_VARIABLE, "int32", json!(0));
    let leaf = looping_under_modifier(&mut graph);
    let exit = graph.event(EXIT_EVENT);
    let condition = graph.condition(CONDITION);
    let own = transition_with(
        exit,
        LEFT_STATE_ID,
        Some(condition),
        None,
        &DISABLE_CONDITION,
    );
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![own], wildcards);
    let file = graph.file(owner);
    assert_the_condition_compiled_without_an_issue(&file);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

// The engine's own query for a state left on an event reads no condition, so it cannot stand in for
// rule (B).
#[test]
fn the_engines_query_for_a_state_left_on_an_event_does_not_evaluate_the_transitions_condition() {
    let file = looping_graph_whose_only_exit_carries_a_condition();
    assert_the_condition_compiled_without_an_issue(&file);

    assert!(the_running_graph_takes(&file, EXIT_EVENT));
}

// A state machine above the owner takes the exit event on its own, so the exit counts for rule (B)
// exactly when it has no condition. The owner itself has no exit in either graph below.
fn looping_owner_whose_only_exit_is_on_the_machine_above(
    ancestors_exit: impl FnOnce(&mut Graph, i32) -> Json,
) -> BehaviorFile {
    let mut graph = Graph::new(MADE_UP_FILE);
    graph.variable(CONDITION_VARIABLE, "int32", json!(0));
    let leaf = looping_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let exit = graph.event(EXIT_EVENT);
    let ancestors_exit = ancestors_exit(&mut graph, exit);
    let outer_start = graph.state("OuterStart", START_STATE_ID, owner, vec![ancestors_exit]);
    let left_clip = graph.clip("OuterLeft", "Left.hkt", "looping");
    let outer_left = graph.state("OuterLeft", LEFT_STATE_ID, left_clip, vec![]);
    let outer = graph.machine("Outer", &[outer_start, outer_left], START_STATE_ID, vec![]);
    graph.file(outer)
}

#[test]
fn an_ancestor_machines_conditioned_transition_on_the_exit_event_refuses_the_entry() {
    let file = looping_owner_whose_only_exit_is_on_the_machine_above(|graph, exit| {
        let condition = graph.condition(CONDITION);
        transition_with(exit, LEFT_STATE_ID, Some(condition), None, &[])
    });
    assert_the_condition_compiled_without_an_issue(&file);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::EntryNeverEnds { .. }
    ));
}

#[test]
fn an_ancestor_machines_unconditioned_transition_on_the_exit_event_counts_as_the_exit() {
    let file = looping_owner_whose_only_exit_is_on_the_machine_above(|_, exit| {
        transition(exit, LEFT_STATE_ID)
    });

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}
#[test]
fn a_candidate_the_start_state_takes_as_its_own_conditioned_transition_is_still_shadowed() {
    let mut graph = Graph::new(MADE_UP_FILE);
    graph.variable(CONDITION_VARIABLE, "int32", json!(0));
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let condition = graph.condition(CONDITION);
    let own = transition_with(instant, LEFT_STATE_ID, Some(condition), None, &[]);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![own], wildcards);
    let file = graph.file(owner);
    assert_the_condition_compiled_without_an_issue(&file);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::NoInstantCandidate
    ));
}

#[test]
fn a_descent_ending_at_a_graph_swap_node_is_refused_as_no_owning_machine() {
    type SwapNodeAt = fn(&mut Graph, i32) -> i32;
    let as_the_root: SwapNodeAt = |_, swap| swap;
    let as_the_start_state_generator: SwapNodeAt = |graph, swap| {
        let start = graph.state("OuterStart", START_STATE_ID, swap, vec![]);
        graph.machine("Outer", &[start], START_STATE_ID, vec![])
    };
    let under_a_modifier: SwapNodeAt = |graph, swap| wrap(graph, Wrapper::Modifier, swap);

    for (name, place) in [
        ("root", as_the_root),
        ("start state generator", as_the_start_state_generator),
        ("under a modifier", under_a_modifier),
    ] {
        let mut graph = Graph::new(MADE_UP_FILE);
        let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
        let root = place(&mut graph, swap);
        let file = graph.file(root);

        assert!(
            matches!(refusal_of(&file), EntryRefusal::NoOwningMachine { .. }),
            "{name}"
        );
    }
}

// A reachable machine whose node fails to decode compiles as an unsupported node. The rule reads
// states, wildcards and the start state only, so the break is invisible to it without a decode check.
#[test]
fn a_reachable_machine_that_fails_to_decode_is_refused_naming_the_decode_failure() {
    for (name, broken_is_the_outer_machine) in
        [("owning machine", false), ("machine above it", true)]
    {
        let mut graph = Graph::new(MADE_UP_FILE);
        let leaf = single_play_under_modifier(&mut graph);
        let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
        let outer_start = graph.state("OuterStart", START_STATE_ID, owner, vec![]);
        let outer = graph.machine("Outer", &[outer_start], START_STATE_ID, vec![]);
        let broken = if broken_is_the_outer_machine {
            outer
        } else {
            owner
        };
        let intact = graph.file(outer);
        let file = file_with_field(&graph, outer, broken, "selfTransitionMode", json!(7));

        assert_eq!(picked(&intact).unwrap(), INSTANT_EVENT, "{name}: intact");
        assert!(
            matches!(refusal_of(&file), EntryRefusal::MachineFailsToDecode { .. }),
            "{name}"
        );
    }
}

type Over = Box<dyn Fn(&mut Graph, i32) -> i32>;

fn offset_animation_over(graph: &mut Graph, inner: i32) -> i32 {
    graph.node(
        "BSOffsetAnimationGenerator",
        Some("Offset"),
        json!({
            "defaultGenerator": inner, "offsetClipGenerator": null,
            "fOffsetVariable": 0.0, "fOffsetRangeStart": 0.0, "fOffsetRangeEnd": 0.0
        }),
    )
}

fn cyclic_blend_over(graph: &mut Graph, inner: i32) -> i32 {
    graph.node(
        "BSCyclicBlendTransitionGenerator",
        Some("Cyclic"),
        json!({
            "blenderGenerator": inner, "eventToFreezeBlendValue": null,
            "eventToCrossBlend": null, "fBlendParameter": 0.0,
            "fTransitionDuration": 0.0, "eBlendCurve": "smooth"
        }),
    )
}

#[test]
fn a_single_play_clip_under_an_offset_animation_or_a_cyclic_blend_seats() {
    let classes: [(&str, Over); 2] = [
        ("offset animation default", Box::new(offset_animation_over)),
        ("cyclic blend", Box::new(cyclic_blend_over)),
    ];

    for (name, over) in &classes {
        let file = flat(
            |graph| {
                let clip = graph.clip("Seated", FIXTURE_ANIMATION, "singlePlay");
                over(graph, clip)
            },
            &INSTANT_AND_BLENDING,
            Exit::Nowhere,
        );

        assert_eq!(picked(&file).unwrap(), INSTANT_EVENT, "{name}");
    }
}

fn graph_whose_owner_sits_under(over: &dyn Fn(&mut Graph, i32) -> i32) -> BehaviorFile {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let owner = owner_machine(&mut graph, leaf, &INSTANT_AND_BLENDING, Exit::Nowhere);
    let root = over(&mut graph, owner);
    graph.file(root)
}

fn mixing_the_owner_with_another_clip(graph: &mut Graph, owner: i32) -> i32 {
    let other = graph.clip("Other", FIXTURE_ANIMATION, "singlePlay");
    let owner_child = graph.blender_child(owner, 0.0, None);
    let other_child = graph.blender_child(other, 1.0, None);
    graph.blender("Mix", &[owner_child, other_child], &[])
}

// An agreement test by design: the rule and the engine are asked the same question per case.
#[test]
fn the_rule_and_the_engine_agree_for_each_wrapper_whether_the_descent_reaches_the_owner() {
    let classes: [(&str, Over, bool); 7] = [
        (
            "modifier generator",
            Box::new(|graph, inner| wrap(graph, Wrapper::Modifier, inner)),
            true,
        ),
        (
            "tagging wrapper",
            Box::new(|graph, inner| wrap(graph, Wrapper::DynamicTagging, inner)),
            true,
        ),
        (
            "state tagging wrapper",
            Box::new(|graph, inner| wrap(graph, Wrapper::StateTagging, inner)),
            true,
        ),
        (
            "bone switch default",
            Box::new(|graph, inner| wrap(graph, Wrapper::BoneSwitch, inner)),
            true,
        ),
        (
            "offset animation default",
            Box::new(offset_animation_over),
            true,
        ),
        ("cyclic blend", Box::new(cyclic_blend_over), true),
        (
            "node with several children",
            Box::new(mixing_the_owner_with_another_clip),
            false,
        ),
    ];

    for (name, over, owner_is_reached) in &classes {
        let rule_finds_the_owner = picked(&graph_whose_owner_sits_under(over)).is_ok();
        let engine_reaches_the_machine = the_replaced_pose_still_shows_in_the_entry_tick(
            graph_whose_owner_sits_under(over),
            BLENDING_EVENT,
        );

        assert_eq!(
            engine_reaches_the_machine, *owner_is_reached,
            "{name}: engine"
        );
        assert_eq!(rule_finds_the_owner, *owner_is_reached, "{name}: rule");
    }
}

fn machine_beside_the_flagged_candidates_and(
    stray: impl FnOnce(&mut Graph) -> Json,
) -> BehaviorFile {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let mut wildcards: Vec<Json> = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    wildcards.push(stray(&mut graph));
    let owner = machine_with(&mut graph, leaf, vec![], wildcards);
    graph.file(owner)
}

#[test]
fn a_wildcard_flagged_disabled_is_no_candidate() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let effect = graph.self_transition_effect(NO_BLEND_SECONDS, "smooth", "default", "blend");
    let disabled_instant = transition_with(
        instant,
        START_STATE_ID,
        None,
        Some(effect),
        &GLOBAL_SELF_AND_DISABLED,
    );
    let blending = entry_wildcard(&mut graph, BLENDING_EVENT, BLEND_SECONDS);
    let owner = machine_with(&mut graph, leaf, vec![], vec![disabled_instant, blending]);
    let file = graph.file(owner);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::NoInstantCandidate
    ));
}

#[test]
fn a_disabled_wildcard_carrying_neither_flag_does_not_refuse_the_entry() {
    let file = machine_beside_the_flagged_candidates(&DISABLED_ONLY);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_wildcard_aimed_at_a_state_the_machine_does_not_have_does_not_refuse_the_entry() {
    let file = machine_beside_the_flagged_candidates_and(|graph| {
        let event = graph.event("strayEnter");
        transition_with(event, MISSING_STATE_ID, None, None, &NEITHER_FLAG)
    });

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_wildcard_aimed_at_a_disabled_state_does_not_refuse_the_entry() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let stray_event = graph.event("strayEnter");
    let stray = transition_with(stray_event, LEFT_STATE_ID, None, None, &NEITHER_FLAG);
    let mut wildcards: Vec<Json> = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    wildcards.push(stray);
    let left_clip = graph.clip("Left", "Left.hkt", "looping");
    let entered = graph.state("Entered", START_STATE_ID, leaf, vec![]);
    let left = graph.state("Left", LEFT_STATE_ID, left_clip, vec![]);
    graph.disable_state(left);
    let owner = graph.machine("Owner", &[entered, left], START_STATE_ID, wildcards);
    let file = graph.file(owner);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_disabled_own_transition_shadows_nothing() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let disabled_own = transition_with(instant, LEFT_STATE_ID, None, None, &DISABLED_ONLY);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![disabled_own], wildcards);
    let file = graph.file(owner);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

// The engine drops an own transition whose target is missing or disabled, so it shadows nothing.
#[test]
fn an_own_transition_aimed_at_a_state_the_machine_does_not_have_shadows_nothing() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let stray = transition_with(instant, MISSING_STATE_ID, None, None, &NEITHER_FLAG);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![stray], wildcards);
    let file = graph.file(owner);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn an_own_transition_aimed_at_a_disabled_state_shadows_nothing() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = single_play_under_modifier(&mut graph);
    let instant = graph.event(INSTANT_EVENT);
    let stray = transition_with(instant, LEFT_STATE_ID, None, None, &NEITHER_FLAG);
    let wildcards: Vec<Json> = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let left_clip = graph.clip("Left", "Left.hkt", "looping");
    let entered = graph.state("Entered", START_STATE_ID, leaf, vec![stray]);
    let left = graph.state("Left", LEFT_STATE_ID, left_clip, vec![]);
    graph.disable_state(left);
    let owner = graph.machine("Owner", &[entered, left], START_STATE_ID, wildcards);
    let file = graph.file(owner);

    assert_eq!(picked(&file).unwrap(), INSTANT_EVENT);
}

#[test]
fn a_disabled_exit_transition_does_not_admit_a_looping_entry() {
    let mut graph = Graph::new(MADE_UP_FILE);
    let leaf = looping_under_modifier(&mut graph);
    let exit = graph.event(EXIT_EVENT);
    let disabled_exit = transition_with(exit, LEFT_STATE_ID, None, None, &DISABLED_ONLY);
    let wildcards = INSTANT_AND_BLENDING
        .iter()
        .map(|&(event, seconds)| entry_wildcard(&mut graph, event, seconds))
        .collect();
    let owner = machine_with(&mut graph, leaf, vec![disabled_exit], wildcards);
    let file = graph.file(owner);

    assert!(matches!(
        refusal_of(&file),
        EntryRefusal::EntryNeverEnds { .. }
    ));
}

fn entered_clip_of(file: &BehaviorFile) -> Option<Arc<str>> {
    entry_of(file, EXIT_EVENT, &skeleton(), &mut TestBehaviors::default())
        .expect("the graph was refused")
        .entered_clip
}

#[test]
fn an_entry_admitted_by_its_single_play_clip_names_the_animation_of_that_clip() {
    for (name, wrapper) in [
        ("modifier generator", Wrapper::Modifier),
        ("tagging wrapper", Wrapper::DynamicTagging),
        ("state tagging wrapper", Wrapper::StateTagging),
        ("bone switch default", Wrapper::BoneSwitch),
    ] {
        let file = flat(
            |graph| clip_under(graph, wrapper, "singlePlay"),
            &INSTANT_AND_BLENDING,
            Exit::Nowhere,
        );

        assert_eq!(
            entered_clip_of(&file).as_deref(),
            Some(FIXTURE_ANIMATION),
            "{name}"
        );
    }
}

#[test]
fn an_entry_admitted_by_its_exit_names_no_clip_to_check() {
    let file = flat(
        looping_under_modifier,
        &INSTANT_AND_BLENDING,
        Exit::OnTheEnteredState,
    );

    assert_eq!(entered_clip_of(&file), None);
}
