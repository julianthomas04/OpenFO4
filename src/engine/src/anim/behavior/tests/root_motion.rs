//! The steps of root motion a tick reports: which clips push one, and which graphs they come from.

use super::*;
use crate::anim::behavior::SwapBlend;
use crate::anim::behavior::runtime::GraphPlace;
use crate::anim::root_motion::RootMotion;

const SWAPPED: &str = "Behaviors\\SwappedBehavior.hkx";
const REPLACING: &str = "Behaviors\\ReplacingBehavior.hkx";
const TABLE_SECONDS: f32 = 2.0;
const TABLE_STEP_X: f32 = 4.0;

/// A clip of `TABLE_SECONDS` that carries a table moving the body by `TABLE_STEP_X` over its length.
fn tabled_clip(name: &str) -> Clip {
    let samples = [0.0, 0.0, 0.0, 0.0, TABLE_STEP_X, 0.0, 0.0, 0.0];
    constant_clip(name, TABLE_SECONDS, 0.0)
        .with_root_motion(Some(RootMotion::new(TABLE_SECONDS, &samples).unwrap()))
}

fn clips() -> TestClips {
    TestClips::default()
        .with("Tabled.hkx", tabled_clip("Tabled"))
        .with("Plain.hkx", constant_clip("Plain", TABLE_SECONDS, 0.0))
}

/// A graph that is one clip generator.
fn clip_graph(file: &str, animation: &str, mode: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let clip = graph.clip("Clip", animation, mode);
    graph.file(clip)
}

fn swap_root() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    graph.file(swap)
}

/// A root graph that blends its swap with a tabled single-play clip of its own.
fn swap_beside_a_clip_root() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    let own_clip = graph.clip("OwnClip", "Tabled.hkx", "singlePlay");
    let swap_child = graph.blender_child(swap, 1.0, None);
    let clip_child = graph.blender_child(own_clip, 1.0, None);
    let blender = graph.blender("Both", &[swap_child, clip_child], &[]);
    graph.file(blender)
}

fn swapped_in(root: &BehaviorFile, behaviors: &mut TestBehaviors) -> BehaviorInstance {
    let mut instance = instance(root, &mut clips());
    instance
        .swap_graph(SWAPPED, behaviors, &mut clips())
        .unwrap();
    instance
}

fn swapping_behaviors(file: BehaviorFile) -> TestBehaviors {
    TestBehaviors::default().with(SWAPPED, file)
}

/// (clip name, clip time before, clip time after) of every step of the tick.
fn steps(output: &AnimOutput) -> Vec<(String, f32, f32)> {
    output
        .root_motion
        .iter()
        .map(|step| (step.clip.name().to_owned(), step.from, step.to))
        .collect()
}

fn assert_steps(output: &AnimOutput, expected: &[(&str, f32, f32)]) {
    let actual = steps(output);
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for ((name, from, to), (expected_name, expected_from, expected_to)) in
        actual.iter().zip(expected)
    {
        assert_eq!(name, expected_name, "{actual:?}");
        assert_close(*from, *expected_from);
        assert_close(*to, *expected_to);
    }
}

#[test]
fn a_single_play_clip_with_a_table_reports_the_clip_times_each_tick_went_between() {
    let mut behaviors = swapping_behaviors(clip_graph(
        "Behaviors/Swapped.hkx",
        "Tabled.hkx",
        "singlePlay",
    ));
    let mut instance = swapped_in(&swap_root(), &mut behaviors);

    let first = tick(&mut instance, 0.5);
    let second = tick(&mut instance, 0.75);

    assert_steps(&first, &[("Tabled", 0.0, 0.5)]);
    assert_steps(&second, &[("Tabled", 0.5, 1.25)]);
}

#[test]
fn a_looping_clip_with_a_table_reports_no_step() {
    let mut behaviors =
        swapping_behaviors(clip_graph("Behaviors/Swapped.hkx", "Tabled.hkx", "looping"));
    let mut instance = swapped_in(&swap_root(), &mut behaviors);

    assert_steps(&tick(&mut instance, 0.5), &[]);
}

#[test]
fn a_single_play_clip_without_a_table_reports_no_step() {
    let mut behaviors = swapping_behaviors(clip_graph(
        "Behaviors/Swapped.hkx",
        "Plain.hkx",
        "singlePlay",
    ));
    let mut instance = swapped_in(&swap_root(), &mut behaviors);

    assert_steps(&tick(&mut instance, 0.5), &[]);
}

#[test]
fn a_graph_a_blended_swap_replaced_reports_no_step_while_it_fades_out() {
    let mut behaviors = swapping_behaviors(clip_graph(
        "Behaviors/Swapped.hkx",
        "Tabled.hkx",
        "singlePlay",
    ))
    .with(
        REPLACING,
        clip_graph("Behaviors/Replacing.hkx", "Plain.hkx", "looping"),
    );
    let mut instance = swapped_in(&swap_root(), &mut behaviors);
    assert_steps(&tick(&mut instance, 0.25), &[("Tabled", 0.0, 0.25)]);

    instance
        .swap_graph_blending(
            REPLACING,
            &mut behaviors,
            &mut clips(),
            SwapBlend::Linear(0.5),
        )
        .unwrap();

    assert_steps(&tick(&mut instance, 0.25), &[]);
}

#[test]
fn a_single_play_clip_with_a_table_outside_the_swapped_graph_reports_no_step() {
    let mut behaviors = swapping_behaviors(clip_graph(
        "Behaviors/Swapped.hkx",
        "Plain.hkx",
        "singlePlay",
    ));
    let mut instance = swapped_in(&swap_beside_a_clip_root(), &mut behaviors);

    assert_steps(&tick(&mut instance, 0.5), &[]);
}

/// A graph entered by `Equip` through a blend of 0.4 s in `event_mode`, whose state plays the
/// tabled clip once.
fn entered_graph(file: &str, event_mode: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let equip = graph.event("Equip");
    let effect = graph.self_transition_effect(0.4, "smooth", event_mode, "blend");
    let clip = graph.clip("EnteredClip", "Tabled.hkx", "singlePlay");
    let entered = graph.state("Entered", 0, clip, vec![]);
    let inner = graph.machine(
        "Inner",
        &[entered],
        0,
        vec![transition_with(
            equip,
            0,
            None,
            Some(effect),
            &["allowSelfTransitionByTransitionFromAnyState"],
        )],
    );
    let wrapped = graph.state("Wrapped", 0, inner, vec![]);
    let outer = graph.machine("Outer", &[wrapped], 0, vec![]);
    graph.file(outer)
}

/// How many steps the ticks of the entry blend report, the swap tick excluded, when the tabled
/// graph is entered through a blend in `event_mode`.
fn steps_through_the_entry_blend(event_mode: &str) -> usize {
    let mut behaviors = TestBehaviors::default()
        .with(
            SWAPPED,
            clip_graph("Behaviors/Swapped.hkx", "Plain.hkx", "looping"),
        )
        .with(
            REPLACING,
            entered_graph("Behaviors/Replacing.hkx", event_mode),
        );
    let mut instance = swapped_in(&swap_root(), &mut behaviors);
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(
            REPLACING,
            &mut behaviors,
            &mut clips(),
            SwapBlend::EntryTransition("Equip"),
        )
        .unwrap();
    let equip = event(&instance, "Equip");
    instance.raise_after_advance(equip);
    tick(&mut instance, 0.1);

    (0..3)
        .map(|_| tick(&mut instance, 0.1).root_motion.len())
        .sum()
}

#[test]
fn the_output_a_blend_discards_leaves_no_step_either() {
    let kept = steps_through_the_entry_blend("processAll");
    let discarded = steps_through_the_entry_blend("ignoreToGenerator");

    assert!(kept > 0, "the blend reports steps when it keeps its output");
    assert_eq!(discarded, 0);
}

/// A graph is swapped in only at the swap nodes of the instance's root graph, so a swap node
/// inside a swapped graph never holds a graph and no instance reaches this rule; it is pinned on
/// the rule itself.
#[test]
fn a_swap_inside_a_graph_that_fades_out_shows_a_graph_that_fades_out_and_any_other_swap_the_current_one()
 {
    assert_eq!(GraphPlace::Outgoing.shown_below(), GraphPlace::Outgoing);
    assert_eq!(GraphPlace::Current.shown_below(), GraphPlace::Current);
    assert_eq!(GraphPlace::Root.shown_below(), GraphPlace::Current);
}
