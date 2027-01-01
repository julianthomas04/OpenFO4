use std::cell::Cell;

use super::*;
use crate::anim::behavior::{SwapBlend, SwapError, Value};
use crate::audio::test_support::SharedBuffer;

const GUN: &str = "Behaviors\\GunBehavior.hkx";
const MELEE: &str = "Behaviors\\MeleeBehavior.hkx";
const THIRD: &str = "Behaviors\\ThirdBehavior.hkx";

/// A root graph that is only a swap node.
fn swap_root() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    graph.event("Fire");
    graph.variable("Speed", "real", json!(0.0));
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    graph.file(swap)
}

/// A swappable graph: states `Ready` (clip `<file>.Ready`) and `Firing`; `Fire` switches to
/// `Firing`. Its start state comes from `iSyncState`, a variable only this graph declares.
fn weapon_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    graph.event("Unrelated");
    let fire = graph.event("Fire");
    let sync = graph.variable("iSyncState", "int32", json!(0));
    let ready_clip = graph.clip("ReadyClip", &format!("{file}.Ready"), "looping");
    let firing_clip = graph.clip("FiringClip", "Firing.hkx", "looping");
    let ready = graph.state("Ready", 0, ready_clip, vec![transition(fire, 1)]);
    let firing = graph.state("Firing", 1, firing_clip, vec![]);
    let machine = graph.machine("Weapon", &[ready, firing], 0, vec![]);
    graph.bind(machine, "startStateId", sync);
    graph.file(machine)
}

fn clips() -> TestClips {
    TestClips::default()
        .with(
            "Behaviors/Gun.hkx.Ready",
            constant_clip("GunReady", 1.0, 2.0),
        )
        .with(
            "Behaviors/Melee.hkx.Ready",
            constant_clip("MeleeReady", 1.0, 3.0),
        )
        .with(
            "Behaviors/Third.hkx.Ready",
            constant_clip("ThirdReady", 1.0, 5.0),
        )
        .with("Other.hkx", constant_clip("Other", 1.0, 7.0))
        .with("Firing.hkx", constant_clip("Firing", 1.0, 9.0))
        .with(
            "Entered.hkx",
            clip_on("Entered", 1.0, &[("Root", 3.0), ("Arm", 8.0)], vec![]),
        )
        .with(
            "Ping.hkx",
            clip_on("Ping", 0.1, &[("Root", 2.0)], vec![marker(0.05, "Ping")]),
        )
}

/// Counts how often each behavior is loaded.
struct CountingBehaviors {
    inner: TestBehaviors,
    loads: Cell<usize>,
}

impl BehaviorResolver for CountingBehaviors {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        self.loads.set(self.loads.get() + 1);
        self.inner.behavior(referrer, raw_behavior_name)
    }

    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String {
        self.inner.identity(referrer, raw_behavior_name)
    }
}

fn behaviors() -> CountingBehaviors {
    CountingBehaviors {
        inner: TestBehaviors::default()
            .with(GUN, weapon_graph("Behaviors/Gun.hkx"))
            .with(MELEE, weapon_graph("Behaviors/Melee.hkx"))
            .with(THIRD, weapon_graph("Behaviors/Third.hkx")),
        loads: Cell::new(0),
    }
}

#[test]
fn a_swapped_graph_runs_in_place_of_the_swap_node_from_the_next_tick() {
    let mut instance = instance(&swap_root(), &mut clips());
    assert_eq!(
        root_x(&tick(&mut instance, 0.1)),
        REST_X,
        "empty until filled"
    );

    let report = instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    assert!(report.is_empty(), "{report:?}");
    let output = tick(&mut instance, 0.1);
    assert_close(root_x(&output), 2.0);
    assert_eq!(output.path(), ["Ready"]);
}

#[test]
fn swapped_graphs_share_events_and_variables_by_name() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    let sync = variable(&instance, "iSyncState");
    let output = instance.tick(0.1, &[(sync, Value::Int(1))], &[]).unwrap();
    assert_eq!(output.path(), ["Firing"], "start state read on activation");

    instance
        .swap_graph(MELEE, &mut behaviors(), &mut clips())
        .unwrap();
    let output = instance.tick(0.1, &[(sync, Value::Int(0))], &[]).unwrap();
    assert_close(root_x(&output), 3.0);
    assert_eq!(
        tick_event(&mut instance, 0.1, "Fire").path(),
        ["Firing"],
        "the root's Fire reaches the swapped graph"
    );
}

#[test]
fn a_graph_is_compiled_once_and_reused_on_later_swaps() {
    let mut instance = instance(&swap_root(), &mut clips());
    let mut behaviors = behaviors();
    for name in [GUN, MELEE, GUN, MELEE, GUN] {
        instance
            .swap_graph(name, &mut behaviors, &mut clips())
            .unwrap();
        tick(&mut instance, 0.1);
    }
    assert_eq!(behaviors.loads.get(), 2);
    assert_close(root_x(&tick(&mut instance, 0.1)), 2.0);
}

#[test]
fn a_swapped_graph_takes_its_bound_variables_once_per_tick_even_when_it_raises_an_event() {
    const QUIET: &str = "Behaviors\\Quiet.hkx";
    const PINGING: &str = "Behaviors\\Pinging.hkx";
    let mut behaviors = TestBehaviors::default()
        .with(QUIET, counting_level("Behaviors/Quiet.hkx", None))
        .with(PINGING, counting_level("Behaviors/Pinging.hkx", Some(0.25)));
    let mut quiet = instance(&swap_root(), &mut clips());
    let mut pinging = instance(&swap_root(), &mut clips());
    quiet
        .swap_graph(QUIET, &mut behaviors, &mut level_clips())
        .unwrap();
    pinging
        .swap_graph(PINGING, &mut behaviors, &mut level_clips())
        .unwrap();

    for update in 0..6 {
        let quiet_x = root_x(&tick(&mut quiet, 0.1));
        let output = tick(&mut pinging, 0.1);
        assert_eq!(
            event_names(&pinging, &output),
            if update == 2 { vec!["Ping"] } else { vec![] },
            "update {update}"
        );
        assert_close(quiet_x, update as f32);
        assert_close(root_x(&output), quiet_x);
    }
}

/// A blended swap keeps the old graph playing and moves the pose from it to the new graph's,
/// linearly over the blend time; afterwards only the new graph plays.
#[test]
fn a_blended_swap_moves_the_pose_from_the_old_graph_to_the_new_one_over_the_blend_time() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);

    instance
        .swap_graph_blending(
            MELEE,
            &mut behaviors(),
            &mut clips(),
            SwapBlend::Linear(0.4),
        )
        .unwrap();
    let blended: Vec<f32> = (0..5).map(|_| root_x(&tick(&mut instance, 0.1))).collect();
    for (actual, expected) in blended.iter().zip([2.25, 2.5, 2.75, 3.0, 3.0]) {
        assert_close(*actual, expected);
    }
}

/// The old graph plays on through the blend: its clips advance and its pose is its current one.
#[test]
fn the_old_graph_of_a_blended_swap_keeps_playing_its_own_state() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick_event(&mut instance, 0.1, "Fire");

    instance
        .swap_graph_blending(
            MELEE,
            &mut behaviors(),
            &mut clips(),
            SwapBlend::Linear(0.4),
        )
        .unwrap();
    let output = tick(&mut instance, 0.2);
    assert_close(root_x(&output), 9.0 + (3.0 - 9.0) * 0.5);
    assert_eq!(
        output.path(),
        ["Ready"],
        "the state path is the new graph's"
    );
}

/// A swap at once, asked for while a blend runs, ends the blend: the new graph shows alone and
/// every graph blending out stops.
#[test]
fn a_swap_at_once_during_a_blend_drops_the_graph_that_was_blending_out() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick_event(&mut instance, 0.1, "Fire");
    instance
        .swap_graph_blending(
            MELEE,
            &mut behaviors(),
            &mut clips(),
            SwapBlend::Linear(0.4),
        )
        .unwrap();
    tick(&mut instance, 0.1);

    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    assert_close(root_x(&tick(&mut instance, 0.1)), 2.0);
}

fn swap_blending(instance: &mut BehaviorInstance, target: &str, seconds: f32) {
    instance
        .swap_graph_blending(
            target,
            &mut behaviors(),
            &mut clips(),
            SwapBlend::Linear(seconds),
        )
        .unwrap();
}

/// An instance showing `GUN` (x = 2) that blends to `MELEE` (x = 3) over 0.4 s and is 0.2 s into
/// it.
fn halfway_from_gun_to_melee() -> BehaviorInstance {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    swap_blending(&mut instance, MELEE, 0.4);
    assert_close(root_x(&tick(&mut instance, 0.1)), 2.25);
    assert_close(root_x(&tick(&mut instance, 0.1)), 2.5);
    instance
}

#[test]
fn a_blended_swap_holds_a_channel_only_the_old_graph_animates() {
    const ARMED: &str = "Behaviors\\ArmedBehavior.hkx";
    let mut armed = Graph::new("Behaviors/Armed.hkx");
    let entered = armed.clip("EnteredClip", "Entered.hkx", "looping");
    let mut behaviors = TestBehaviors::default()
        .with(ARMED, armed.file(entered))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    instance
        .swap_graph(ARMED, &mut behaviors, &mut clips())
        .unwrap();
    assert_close(arm_x(&tick(&mut instance, 0.1)), 8.0);

    instance
        .swap_graph_blending(MELEE, &mut behaviors, &mut clips(), SwapBlend::Linear(0.4))
        .unwrap();
    for _ in 0..4 {
        let output = tick(&mut instance, 0.1);
        assert_close(root_x(&output), 3.0);
        assert_close(arm_x(&output), 8.0);
    }
}

/// A clip that only turns `Root`.
fn turn_clip(name: &str) -> Clip {
    let turn = glam::Quat::from_rotation_z(0.5);
    let track = NodeTrack {
        node_name: "Root".to_owned(),
        translation: None,
        rotation: Some(Keys::new(vec![0.0, 1.0], vec![turn, turn], Interpolation::Linear).unwrap()),
        scale: None,
    };
    Clip::new(name.to_owned(), 1.0, Cycle::Loop, vec![track], vec![]).unwrap()
}

#[test]
fn a_swapped_in_graph_holds_what_its_blended_clip_does_not_key() {
    const ARMED: &str = "Behaviors\\ArmedBehavior.hkx";
    const TURNING: &str = "Behaviors\\TurningBehavior.hkx";
    let mut armed = Graph::new("Behaviors/Armed.hkx");
    let entered = armed.clip("EnteredClip", "Entered.hkx", "looping");
    let mut turning = Graph::new("Behaviors/Turning.hkx");
    let turn = turning.clip("TurnClip", "Turn.hkx", "looping");
    let turn_child = turning.blender_child(turn, 1.0, None);
    let blender = turning.blender("TurnBlender", &[turn_child], &[]);
    let mut behaviors = TestBehaviors::default()
        .with(ARMED, armed.file(entered))
        .with(TURNING, turning.file(blender));
    let with_turn = || clips().with("Turn.hkx", turn_clip("Turn"));
    let mut instance = instance(&swap_root(), &mut with_turn());
    instance.set_unanimated_channels(crate::anim::behavior::UnanimatedChannels::HoldLast);
    instance
        .swap_graph(ARMED, &mut behaviors, &mut with_turn())
        .unwrap();
    assert_close(root_x(&tick(&mut instance, 0.1)), 3.0);

    instance
        .swap_graph(TURNING, &mut behaviors, &mut with_turn())
        .unwrap();
    let output = tick(&mut instance, 0.1);

    assert_close(root_x(&output), 3.0);
    assert_close(arm_x(&output), 8.0);
}

/// A root machine whose state `Slot` holds the swap node and whose state `Other` plays a clip
/// (x = 7). `Leave` and `Return` switch between the two at once; `Again` enters `Slot` again from
/// itself with a blend over 0.4 s.
fn slotted_root() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Root.hkx");
    let leave = graph.event("Leave");
    let back = graph.event("Return");
    let again = graph.event("Again");
    graph.event("Fire");
    graph.variable("Speed", "real", json!(0.0));
    let swap = graph.node("BSBehaviorGraphSwapGenerator", Some("Swap"), json!({}));
    let other_clip = graph.clip("OtherClip", "Other.hkx", "looping");
    let effect = graph.self_transition_effect(0.4, "linear", "default", "blend");
    let slot = graph.state(
        "Slot",
        0,
        swap,
        vec![
            transition(leave, 1),
            transition_with(again, 0, None, Some(effect), &[]),
        ],
    );
    let other = graph.state("Other", 1, other_clip, vec![transition(back, 0)]);
    let machine = graph.machine("Root", &[slot, other], 0, vec![]);
    graph.file(machine)
}

/// Leaving the state that holds the swap node ends the graphs blending out with the rest: the
/// swapped-in graph starts afresh on return, with nothing fading out under it.
#[test]
fn leaving_the_state_that_holds_the_swap_ends_the_graphs_blending_out() {
    let mut instance = instance(&slotted_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    swap_blending(&mut instance, MELEE, 0.4);
    tick(&mut instance, 0.1);

    assert_close(root_x(&tick_event(&mut instance, 0.1, "Leave")), 7.0);
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Return")), 3.0);
}

/// A state holding the swap node cannot be set aside to fade out of: entering it again from
/// itself with a blend restarts it, and the swapped-in graph starts afresh.
#[test]
fn a_state_holding_the_swap_restarts_when_it_is_entered_again_with_a_blend() {
    let mut instance = instance(&slotted_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Fire")), 9.0);

    assert_close(root_x(&tick_event(&mut instance, 0.1, "Again")), 2.0);
}

/// A swap whose entry event is not the first event the new graph receives: an event the new graph
/// raises as it starts comes before it, and does not decide how the old graph gives way.
#[test]
fn an_event_before_the_entry_event_does_not_decide_how_the_old_graph_gives_way() {
    let mut behaviors = TestBehaviors::default()
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"))
        .with(ENTERED, announcing_entered_graph("Behaviors/Entered.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(
            ENTERED,
            &mut behaviors,
            &mut clips(),
            SwapBlend::EntryTransition("Equip"),
        )
        .unwrap();
    let equip = event(&instance, "Equip");
    instance.raise_after_advance(equip);

    let blended: Vec<f32> = (0..2).map(|_| root_x(&tick(&mut instance, 0.1))).collect();
    for (actual, expected) in blended.iter().zip([2.0, 2.15625]) {
        assert_close(*actual, expected);
    }
}

/// Two blends that end in the same tick end both graphs blending out in it.
#[test]
fn graphs_blending_out_under_blends_that_end_together_stop_together() {
    let mut behaviors = TestBehaviors::default()
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"))
        .with(PINGING, pinging_graph("Behaviors/Pinging.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    let mut swap_to = |instance: &mut BehaviorInstance, target: &str, seconds: f32| {
        instance
            .swap_graph_blending(
                target,
                &mut behaviors,
                &mut clips(),
                SwapBlend::Linear(seconds),
            )
            .unwrap();
    };
    swap_to(&mut instance, PINGING, 0.4);
    let mut pings = Vec::new();
    for tick_index in 0..5 {
        if tick_index == 2 {
            swap_to(&mut instance, MELEE, 0.2);
        }
        let output = tick(&mut instance, 0.1);
        pings.push(
            output
                .annotations
                .iter()
                .filter(|annotation| annotation.text == "Ping")
                .count(),
        );
    }
    assert_eq!(pings, [1, 1, 1, 0, 0]);
}

/// A swap asked for while a blend runs chains a blend over it: the graphs blending out keep
/// fading on their own clocks under the new one, and a graph that has faded in fully ends the
/// graphs under it. At 0.1 s into the second blend `GUN` is 0.75 faded out under `MELEE`, and
/// `MELEE` 0.25 under `THIRD`: 0.1875, 0.5625 and 0.25 of the pose.
#[test]
fn a_swap_during_a_blend_chains_a_blend_over_the_running_one() {
    let mut instance = halfway_from_gun_to_melee();
    swap_blending(&mut instance, THIRD, 0.4);
    let chained: Vec<f32> = (0..5).map(|_| root_x(&tick(&mut instance, 0.1))).collect();
    for (actual, expected) in chained.iter().zip([3.3125, 4.0, 4.5, 5.0, 5.0]) {
        assert_close(*actual, expected);
    }
}

/// Of two swaps asked for in one tick the later one takes effect: the graph showing then fades
/// into it, and the earlier one's graph never shows.
#[test]
fn of_two_swaps_asked_for_in_one_tick_only_the_later_one_takes_effect() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    swap_blending(&mut instance, MELEE, 0.4);
    swap_blending(&mut instance, THIRD, 0.4);
    let blended: Vec<f32> = (0..4).map(|_| root_x(&tick(&mut instance, 0.1))).collect();
    for (actual, expected) in blended.iter().zip([2.75, 3.5, 4.25, 5.0]) {
        assert_close(*actual, expected);
    }
}

/// A blend over no finite time is no blend.
#[test]
fn a_blend_over_an_infinite_time_switches_at_once() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    swap_blending(&mut instance, MELEE, f32::INFINITY);
    assert_close(root_x(&tick(&mut instance, 0.1)), 3.0);
}

/// An entry event that does not come in the tick of the swap does not leave the old graph's pose
/// showing alone: the new graph replaces it from the next tick on.
#[test]
fn a_swap_whose_entry_event_never_comes_switches_in_the_next_tick() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(
            MELEE,
            &mut behaviors(),
            &mut clips(),
            SwapBlend::EntryTransition("Fire"),
        )
        .unwrap();
    assert_close(root_x(&tick(&mut instance, 0.1)), 2.0);
    assert_close(root_x(&tick(&mut instance, 0.1)), 3.0);
}

const LEAVING: &str = "Behaviors\\Leaving.hkx";

/// A graph whose clip raises `Fire` when it is deactivated.
fn leaving_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let fire = graph.event("Fire");
    let on_deactivate = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnLeave"),
        json!({ "enable": true, "event": { "id": fire, "payload": null } }),
    );
    let clip = graph.clip("Clip", "Firing.hkx", "looping");
    let modified = graph.modifier_generator(on_deactivate, clip);
    graph.file(modified)
}

fn leaving_and_ready() -> TestBehaviors {
    TestBehaviors::default()
        .with(LEAVING, leaving_graph("Behaviors/Leaving.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"))
}

/// A swap at once ends the replaced graph inside the swap's tick, and what it raises as it ends
/// is raised then, unlike the end of a graph blending out.
#[test]
fn a_swap_at_once_raises_what_the_replaced_graph_raises_as_it_ends() {
    let mut behaviors = leaving_and_ready();
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(LEAVING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph(MELEE, &mut behaviors, &mut clips())
        .unwrap();

    let output = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &output), ["Fire"]);
}

const ROOT_STATE_LEFT: &str = "RootStateLeft";

/// As the player's furniture graph: the one state of its root machine notifies on exit, and its
/// generator raises `Fire` when it is deactivated.
fn leaving_root_machine_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let fire = graph.event("Fire");
    let left = graph.event(ROOT_STATE_LEFT);
    let on_deactivate = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnLeave"),
        json!({ "enable": true, "event": { "id": fire, "payload": null } }),
    );
    let clip = graph.clip("Clip", "Firing.hkx", "looping");
    let modified = graph.modifier_generator(on_deactivate, clip);
    let state = graph.state("Seated", 0, modified, vec![]);
    graph.notify_on_exit(state, left);
    let machine = graph.machine("Root", &[state], 0, vec![]);
    graph.file(machine)
}

#[test]
fn a_swap_at_once_raises_the_deactivate_modifiers_event_once_and_not_the_root_states_exit_notify() {
    let mut behaviors = TestBehaviors::default()
        .with(LEAVING, leaving_root_machine_graph("Behaviors/Leaving.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(LEAVING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph(MELEE, &mut behaviors, &mut clips())
        .unwrap();

    let output = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &output), ["Fire"]);
}

/// The end of a graph blending out raises nothing either: its `Fire` on deactivation does not
/// switch the new graph's `Ready` to `Firing`.
#[test]
fn a_graph_blending_out_raises_no_event_when_it_ends() {
    let mut behaviors = leaving_and_ready();
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(LEAVING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(MELEE, &mut behaviors, &mut clips(), SwapBlend::Linear(0.2))
        .unwrap();

    for _ in 0..4 {
        let output = tick(&mut instance, 0.1);
        assert_eq!(output.path(), ["Ready"]);
        assert_eq!(event_names(&instance, &output), Vec::<String>::new());
    }
}

const ENTERED: &str = "Behaviors\\Entered.hkx";
const PINGING: &str = "Behaviors\\Pinging.hkx";

/// A graph whose machine `Inner` (one state, clip x = 3) is the one state of `Outer`. `Equip`
/// enters `Inner`'s state again from itself with a blend over 0.4 s on a smooth curve, in
/// `event_mode`; `Outer` has no transition on it.
fn entered_graph(file: &str, event_mode: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let equip = graph.event("Equip");
    let effect = graph.self_transition_effect(0.4, "smooth", event_mode, "blend");
    let clip = graph.clip("EnteredClip", "Entered.hkx", "looping");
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

/// [`entered_graph`] whose state raises `Entered` as it is entered, before any event reaches it.
fn announcing_entered_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let equip = graph.event("Equip");
    let announce = graph.event("Entered");
    let effect = graph.self_transition_effect(0.4, "smooth", "default", "blend");
    let clip = graph.clip("EnteredClip", "Entered.hkx", "looping");
    let entered = graph.state("Entered", 0, clip, vec![]);
    graph.notify_on_enter(entered, announce);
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

/// A graph whose clip (x = 2) annotates `Ping` and raises `Fire` every 0.1 s.
fn pinging_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let fire = graph.event("Fire");
    let clip = graph.clip_with_triggers(
        "Ping",
        "Ping.hkx",
        "looping",
        vec![trigger(0.05, fire, false)],
    );
    graph.file(clip)
}

/// An instance running `first`, swapped to `ENTERED` (built with `event_mode`) entered by `Equip`.
fn entering(first: &str, event_mode: &str, entry_event: &str) -> BehaviorInstance {
    let mut behaviors = TestBehaviors::default()
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"))
        .with(PINGING, pinging_graph("Behaviors/Pinging.hkx"))
        .with(ENTERED, entered_graph("Behaviors/Entered.hkx", event_mode));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(first, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(
            ENTERED,
            &mut behaviors,
            &mut clips(),
            SwapBlend::EntryTransition(entry_event),
        )
        .unwrap();
    let event = event(&instance, entry_event);
    instance.raise_after_advance(event);
    instance
}

/// The transition the entry event takes nearest the new graph's root governs the swap: the old
/// graph's pose fades out over its duration on its curve, starting in the tick after the swap.
#[test]
fn a_swap_entered_by_an_event_fades_as_the_transition_the_event_takes_in_the_new_graph() {
    let mut instance = entering(GUN, "default", "Equip");
    let blended: Vec<f32> = (0..5).map(|_| root_x(&tick(&mut instance, 0.1))).collect();
    for (actual, expected) in blended.iter().zip([2.0, 2.15625, 2.5, 2.84375, 3.0]) {
        assert_close(*actual, expected);
    }
}

/// A joint only the new graph animates fades in from the reference pose with the new graph's
/// weight instead of taking the new graph's value at once.
#[test]
fn a_joint_only_the_new_graph_animates_fades_in_with_its_weight() {
    let mut instance = entering(GUN, "default", "Equip");
    let arms: Vec<f32> = (0..5).map(|_| arm_x(&tick(&mut instance, 0.1))).collect();
    for (actual, weight) in arms.iter().zip([0.0, 0.15625, 0.5, 0.84375, 1.0]) {
        assert_close(*actual, REST_X + (8.0 - REST_X) * weight);
    }
}

#[test]
fn a_swap_entered_by_an_event_the_new_graph_takes_no_transition_on_switches_at_once() {
    let mut instance = entering(GUN, "default", "Unrelated");
    assert_close(root_x(&tick(&mut instance, 0.1)), 3.0);
}

/// How often the replaced graph annotates `Ping` in the ticks of the swap and its blend.
fn pings_through_the_entry(event_mode: &str) -> usize {
    let mut instance = entering(PINGING, event_mode, "Equip");
    let outputs: Vec<AnimOutput> = (0..4).map(|_| tick(&mut instance, 0.1)).collect();
    outputs
        .iter()
        .flat_map(|output| &output.annotations)
        .filter(|annotation| annotation.text == "Ping")
        .count()
}

/// The replaced graph is what the entry transition leaves: once the transition starts, its
/// annotations count only as the effect's event mode allows.
#[test]
fn the_replaced_graph_annotates_through_the_entry_only_as_the_event_mode_allows() {
    assert_eq!(
        pings_through_the_entry("ignoreFromGenerator"),
        1,
        "the swap tick's"
    );
    assert_eq!(pings_through_the_entry("processAll"), 4);
}

/// How often the graph the second swap replaces under the first annotates `Ping` while the
/// second swap's entry blend, in `event_mode`, runs over the first blend.
fn pings_through_a_chained_entry(event_mode: &str) -> usize {
    let mut behaviors = TestBehaviors::default()
        .with(PINGING, pinging_graph("Behaviors/Pinging.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"))
        .with(ENTERED, entered_graph("Behaviors/Entered.hkx", event_mode));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(PINGING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(MELEE, &mut behaviors, &mut clips(), SwapBlend::Linear(0.4))
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(
            ENTERED,
            &mut behaviors,
            &mut clips(),
            SwapBlend::EntryTransition("Equip"),
        )
        .unwrap();
    let equip = event(&instance, "Equip");
    instance.raise_after_advance(equip);

    let outputs: Vec<AnimOutput> = (0..2).map(|_| tick(&mut instance, 0.1)).collect();
    outputs
        .iter()
        .flat_map(|output| &output.annotations)
        .filter(|annotation| annotation.text == "Ping")
        .count()
}

/// A graph under the one a chained entry blend leaves is left by that blend as well: its
/// annotations count only as the entry transition's event mode allows.
#[test]
fn a_graph_under_a_chained_entry_blend_annotates_only_as_the_event_mode_allows() {
    assert_eq!(
        pings_through_a_chained_entry("ignoreFromGenerator"),
        1,
        "the swap tick's"
    );
    assert_eq!(pings_through_a_chained_entry("processAll"), 2);
}

/// Once a graph has faded out it stops: it annotates no more.
#[test]
fn a_graph_that_has_faded_out_annotates_no_more() {
    let mut behaviors = TestBehaviors::default()
        .with(PINGING, pinging_graph("Behaviors/Pinging.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(PINGING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(MELEE, &mut behaviors, &mut clips(), SwapBlend::Linear(0.2))
        .unwrap();

    let pings: Vec<usize> = (0..5)
        .map(|_| {
            let output = tick(&mut instance, 0.1);
            output
                .annotations
                .iter()
                .filter(|annotation| annotation.text == "Ping")
                .count()
        })
        .collect();
    assert_eq!(pings, [1, 0, 0, 0, 0]);
}

/// A graph blending out raises nothing into the graph that replaced it, nor into the tick's
/// output: its clip's `Fire` does not switch the new graph's `Ready` to `Firing`.
#[test]
fn a_graph_blending_out_raises_no_event() {
    let mut behaviors = TestBehaviors::default()
        .with(PINGING, pinging_graph("Behaviors/Pinging.hkx"))
        .with(MELEE, weapon_graph("Behaviors/Melee.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(PINGING, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(MELEE, &mut behaviors, &mut clips(), SwapBlend::Linear(0.4))
        .unwrap();

    for _ in 0..3 {
        let output = tick(&mut instance, 0.1);
        assert_eq!(output.path(), ["Ready"]);
        assert_eq!(event_names(&instance, &output), Vec::<String>::new());
    }
}

/// A graph that declares `iLevel` (initial 3) and nothing else.
fn level_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    graph.variable("iLevel", "int32", json!(3));
    let clip = graph.clip("Clip", "Firing.hkx", "looping");
    graph.file(clip)
}

/// A graph that declares no variable.
fn bare_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let clip = graph.clip("Clip", "Firing.hkx", "looping");
    graph.file(clip)
}

const LEVELED: &str = "Behaviors\\Leveled.hkx";

/// A graph whose pose is `Level` (x = 0 to 100), a variable `weapon_graph` does not declare.
fn leveled_graph(file: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let level = graph.variable("Level", "real", json!(0.0));
    let blender = level_blend(&mut graph, level, vec![]);
    graph.file(blender)
}

/// The graph that stays and the graphs blending out under it: the variables the graph that
/// stays does not declare go back to their initial values when an older graph ends, but not
/// those a graph still blending out declares, which it reads live. `Level` (50 in every tick)
/// drives the middle graph's pose, which is 0.75 of the pose when the oldest graph ends.
#[test]
fn an_older_graph_ending_leaves_the_variables_a_graph_still_blending_out_declares() {
    const BARE: &str = "Behaviors\\Bare.hkx";
    let mut behaviors = TestBehaviors::default()
        .with(BARE, bare_graph("Behaviors/Bare.hkx"))
        .with(LEVELED, leveled_graph("Behaviors/Leveled.hkx"))
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"));
    let mut clips = clips()
        .with("Low.hkx", constant_clip("Low", 1.0, 0.0))
        .with("High.hkx", constant_clip("High", 1.0, 100.0));
    let mut instance = instance(&swap_root(), &mut clips);
    instance
        .swap_graph(BARE, &mut behaviors, &mut clips)
        .unwrap();
    tick(&mut instance, 0.1);
    instance
        .swap_graph_blending(LEVELED, &mut behaviors, &mut clips, SwapBlend::Linear(0.2))
        .unwrap();
    let level = variable(&instance, "Level");
    let write = [(level, Value::Real(50.0))];
    instance.tick(0.1, &write, &[]).unwrap();
    instance
        .swap_graph_blending(GUN, &mut behaviors, &mut clips, SwapBlend::Linear(0.4))
        .unwrap();

    let output = instance.tick(0.1, &write, &[]).unwrap();
    assert_close(root_x(&output), 0.75 * 50.0 + 0.25 * 2.0);
}

/// One tick of 0.125 s (exact in binary) with `Level` written to 50, as a caller driving it does.
fn tick_leveled(instance: &mut BehaviorInstance, level: VariableId) -> Value {
    instance
        .tick(0.125, &[(level, Value::Real(50.0))], &[])
        .unwrap();
    instance.variables().variable(level)
}

/// The graph blending out that declares a variable is the last to end: the variable goes back to
/// its initial value in the tick it ends, not before.
#[test]
fn a_variable_goes_back_when_the_last_graph_blending_out_that_declares_it_ends() {
    let mut behaviors = TestBehaviors::default()
        .with(LEVELED, leveled_graph("Behaviors/Leveled.hkx"))
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"));
    let mut clips = clips()
        .with("Low.hkx", constant_clip("Low", 1.0, 0.0))
        .with("High.hkx", constant_clip("High", 1.0, 100.0));
    let mut instance = instance(&swap_root(), &mut clips);
    instance
        .swap_graph(LEVELED, &mut behaviors, &mut clips)
        .unwrap();
    let level = variable(&instance, "Level");
    tick_leveled(&mut instance, level);
    instance
        .swap_graph_blending(GUN, &mut behaviors, &mut clips, SwapBlend::Linear(0.25))
        .unwrap();

    assert_eq!(tick_leveled(&mut instance, level), Value::Real(50.0));
    assert_eq!(tick_leveled(&mut instance, level), Value::Real(0.0));
}

/// Of the graphs blending out, the oldest ends while one that declares the variable and a newer
/// one that does not both go on: the variable stays until the one that declares it ends, whichever
/// graph is the newest.
#[test]
fn a_graph_blending_out_that_declares_a_variable_keeps_it_under_a_newer_one_that_does_not() {
    const BARE: &str = "Behaviors\\Bare.hkx";
    let mut behaviors = TestBehaviors::default()
        .with(BARE, bare_graph("Behaviors/Bare.hkx"))
        .with(LEVELED, leveled_graph("Behaviors/Leveled.hkx"))
        .with(GUN, weapon_graph("Behaviors/Gun.hkx"));
    let mut clips = clips()
        .with("Low.hkx", constant_clip("Low", 1.0, 0.0))
        .with("High.hkx", constant_clip("High", 1.0, 100.0));
    let mut instance = instance(&swap_root(), &mut clips);
    instance
        .swap_graph(BARE, &mut behaviors, &mut clips)
        .unwrap();
    tick(&mut instance, 0.125);
    instance
        .swap_graph_blending(
            LEVELED,
            &mut behaviors,
            &mut clips,
            SwapBlend::Linear(0.375),
        )
        .unwrap();
    let level = variable(&instance, "Level");
    tick_leveled(&mut instance, level);
    instance
        .swap_graph_blending(BARE, &mut behaviors, &mut clips, SwapBlend::Linear(0.5))
        .unwrap();
    tick_leveled(&mut instance, level);
    instance
        .swap_graph_blending(GUN, &mut behaviors, &mut clips, SwapBlend::Linear(0.75))
        .unwrap();

    // The oldest graph ends in the first of these ticks, the one that declares `Level` in the last.
    assert_eq!(tick_leveled(&mut instance, level), Value::Real(50.0));
    assert_eq!(tick_leveled(&mut instance, level), Value::Real(50.0));
    assert_eq!(tick_leveled(&mut instance, level), Value::Real(0.0));
}

/// The rule the Pip-Boy's graph shows in vanilla (`iSyncWeaponDrawState`, which it does not
/// declare, is back at its initial value when the weapon graph returns): a swap puts every
/// variable the incoming graph does not declare back to its initial value, the root's as well as
/// one only an earlier swapped graph declares; variables it declares keep their values.
#[test]
fn a_swap_resets_the_variables_the_incoming_graph_does_not_declare() {
    const LEVEL: &str = "Behaviors\\Level.hkx";
    const BARE: &str = "Behaviors\\Bare.hkx";
    let mut behaviors = TestBehaviors::default()
        .with(LEVEL, level_graph("Behaviors/Level.hkx"))
        .with(BARE, bare_graph("Behaviors/Bare.hkx"));
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(LEVEL, &mut behaviors, &mut clips())
        .unwrap();
    let level = variable(&instance, "iLevel");
    let speed = variable(&instance, "Speed");
    instance
        .tick(
            0.1,
            &[(level, Value::Int(7)), (speed, Value::Real(2.0))],
            &[],
        )
        .unwrap();

    instance
        .swap_graph(LEVEL, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    assert_eq!(instance.variables().variable(level), Value::Int(7));
    assert_eq!(instance.variables().variable(speed), Value::Real(0.0));

    instance
        .tick(0.1, &[(speed, Value::Real(2.0))], &[])
        .unwrap();
    instance
        .swap_graph(BARE, &mut behaviors, &mut clips())
        .unwrap();
    tick(&mut instance, 0.1);
    assert_eq!(instance.variables().variable(level), Value::Int(3));
    assert_eq!(instance.variables().variable(speed), Value::Real(0.0));
}

/// What is written in the tick of a swap at once stays: only the variables the incoming graph does
/// not declare go back to their initial values, at the swap's request, before the tick's writes.
#[test]
fn a_variable_written_in_the_tick_of_a_swap_at_once_keeps_its_value() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    let speed = variable(&instance, "Speed");
    instance
        .tick(0.1, &[(speed, Value::Real(2.0))], &[])
        .unwrap();
    assert_eq!(instance.variables().variable(speed), Value::Real(2.0));
}

/// A variable both graphs declare carries over the swap: the start state it names is taken.
#[test]
fn a_variable_both_graphs_declare_keeps_its_value_over_a_swap() {
    let mut instance = instance(&swap_root(), &mut clips());
    instance
        .swap_graph(GUN, &mut behaviors(), &mut clips())
        .unwrap();
    let sync = variable(&instance, "iSyncState");
    instance.tick(0.1, &[(sync, Value::Int(1))], &[]).unwrap();

    instance
        .swap_graph(MELEE, &mut behaviors(), &mut clips())
        .unwrap();
    assert_eq!(tick(&mut instance, 0.1).path(), ["Firing"]);
}

#[test]
fn swap_errors_name_their_cause() {
    let mut graph = Graph::new("Behaviors/Plain.hkx");
    let clip = graph.clip("Clip", "Firing.hkx", "looping");
    let mut plain = instance(&graph.file(clip), &mut clips());
    assert!(matches!(
        plain.swap_graph(GUN, &mut behaviors(), &mut clips()),
        Err(SwapError::NoSwapNode)
    ));

    let mut instance = instance(&swap_root(), &mut clips());
    assert!(matches!(
        instance.swap_graph("Behaviors\\Nope.hkx", &mut behaviors(), &mut clips()),
        Err(SwapError::UnresolvedBehavior(name)) if name == "Behaviors\\Nope.hkx"
    ));
}

#[test]
fn a_swap_reports_the_clips_it_cannot_bind() {
    let mut instance = instance(&swap_root(), &mut clips());
    let report = instance
        .swap_graph(GUN, &mut behaviors(), &mut TestClips::default())
        .unwrap();
    assert_eq!(report.entries().len(), 2);
}

/// A gun graph whose `Ready` state raises `Fire` with two payloads, one of them empty.
fn gun_file_with_a_payload() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Gun.hkx");
    let fire = graph.event("Fire");
    let clip = graph.clip("ReadyClip", "Behaviors/Gun.hkx.Ready", "looping");
    let ready = graph.state("Ready", 0, clip, vec![]);
    let machine = graph.machine("Weapon", &[ready], 0, vec![]);
    let mut document = graph.json(machine);
    document["nodes"][usize::try_from(ready).unwrap()]["fields"]["enterNotifyEvents"] =
        json!([{ "id": fire, "payload": "Boom.Node" }, { "id": fire, "payload": "" }]);
    serde_json::from_value(document).unwrap()
}

fn gun_with_a_payload() -> TestBehaviors {
    TestBehaviors::default().with(GUN, gun_file_with_a_payload())
}

const MESHES_RELATIVE_GUN: &str = "Meshes\\Behaviors\\GunBehavior.hkx";

/// Finds files like [`TestBehaviors`], and names a graph as a unit's resolver does: the same
/// whatever the case, the slashes or a leading meshes folder, and apart from other units.
struct UnitBehaviors {
    unit: &'static str,
    inner: TestBehaviors,
    reads: Cell<usize>,
}

impl UnitBehaviors {
    fn new(unit: &'static str, inner: TestBehaviors) -> Self {
        Self {
            unit,
            inner,
            reads: Cell::new(0),
        }
    }
}

impl BehaviorResolver for UnitBehaviors {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        self.reads.set(self.reads.get() + 1);
        self.inner.behavior(referrer, raw_behavior_name)
    }

    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String {
        let name = self.inner.identity(referrer, raw_behavior_name);
        let below_meshes = name.strip_prefix("meshes/").unwrap_or(&name);
        format!("{}:{below_meshes}", self.unit)
    }
}

/// One file of the unit, found under the name with and without the meshes folder.
fn the_gun_under_both_spellings() -> UnitBehaviors {
    let loud = gun_file_with_a_payload();
    UnitBehaviors::new(
        "unit",
        TestBehaviors::default()
            .with(GUN, loud.clone())
            .with(MESHES_RELATIVE_GUN, loud),
    )
}

const GUN_PAYLOAD_WARNING: &str = "WARN behavior: Behaviors\\GunBehavior.hkx: 1 payloads of the event 'Fire' are not delivered, e.g. 'Boom.Node'";

#[test]
fn the_payloads_of_a_swapped_in_graph_are_logged_once_when_it_is_compiled() {
    let mut behaviors = gun_with_a_payload();
    let mut instance = instance(&swap_root(), &mut clips());
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    instance
        .swap_graph(GUN, &mut behaviors, &mut clips())
        .unwrap();
    instance
        .swap_graph(GUN, &mut behaviors, &mut clips())
        .unwrap();

    drop(guard);
    assert_eq!(log.drain().trim(), GUN_PAYLOAD_WARNING);
}

#[test]
fn the_payloads_of_a_graph_swapped_into_many_instances_are_logged_once_for_all() {
    let mut behaviors = gun_with_a_payload();
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    for _ in 0..3 {
        instance(&swap_root(), &mut clips())
            .swap_graph(GUN, &mut behaviors, &mut clips())
            .unwrap();
    }

    drop(guard);
    assert_eq!(log.drain().trim(), GUN_PAYLOAD_WARNING);
}

#[test]
fn the_payloads_of_one_graph_asked_for_by_two_spellings_are_logged_once() {
    let mut behaviors = the_gun_under_both_spellings();
    let mut instance = instance(&swap_root(), &mut clips());
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    for spelling in [GUN, MESHES_RELATIVE_GUN] {
        instance
            .swap_graph(spelling, &mut behaviors, &mut clips())
            .unwrap();
    }

    drop(guard);
    assert_eq!(log.drain().trim(), GUN_PAYLOAD_WARNING);
}

#[test]
fn one_file_asked_for_by_two_spellings_is_read_and_compiled_once() {
    let mut behaviors = the_gun_under_both_spellings();
    let mut instance = instance(&swap_root(), &mut clips());

    for spelling in [GUN, MESHES_RELATIVE_GUN] {
        instance
            .swap_graph(spelling, &mut behaviors, &mut clips())
            .unwrap();
    }

    assert_eq!(behaviors.reads.get(), 1);
}

#[test]
fn the_payloads_of_two_graphs_asked_for_by_one_name_in_two_units_are_each_logged() {
    let log = SharedBuffer::default();
    let guard = log.capture("warn");

    for unit in ["unit-a", "unit-b"] {
        let mut behaviors = UnitBehaviors::new(unit, gun_with_a_payload());
        instance(&swap_root(), &mut clips())
            .swap_graph(GUN, &mut behaviors, &mut clips())
            .unwrap();
    }

    drop(guard);
    let log = log.drain();
    assert_eq!(
        log.lines().map(str::trim).collect::<Vec<_>>(),
        [GUN_PAYLOAD_WARNING, GUN_PAYLOAD_WARNING]
    );
}

const SHARED_SEAT: &str = "Shared\\Behaviors\\Seat.hkx";

/// Files by their path below the meshes folder. As a unit's resolver does, it finds a
/// unit-relative reference (`Behaviors\…`) in the unit of the file holding it; the running unit is
/// the meshes folder itself, so its files are named `Behaviors\…` there.
#[derive(Default)]
struct FilesByUnit(HashMap<String, Arc<BehaviorFile>>);

impl FilesByUnit {
    fn with(mut self, path: &str, file: BehaviorFile) -> Self {
        let key = self.identity(None, path);
        self.0.insert(key, Arc::new(file));
        self
    }
}

impl BehaviorResolver for FilesByUnit {
    fn behavior(
        &mut self,
        referrer: Option<&str>,
        raw_behavior_name: &str,
    ) -> Option<Arc<BehaviorFile>> {
        self.0
            .get(&self.identity(referrer, raw_behavior_name))
            .cloned()
    }

    fn identity(&self, referrer: Option<&str>, raw_behavior_name: &str) -> String {
        let name = raw_behavior_name.replace('\\', "/").to_lowercase();
        match referrer.and_then(|referrer| referrer.split_once("/behaviors/")) {
            Some((unit, _)) if name.starts_with("behaviors/") => format!("{unit}/{name}"),
            _ => name,
        }
    }
}

/// A seat graph that is only a reference to `Behaviors\Pose.hkx`.
fn seat_graph() -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Seat.hkx");
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("PoseReference"),
        json!({ "behaviorName": "Behaviors\\Pose.hkx" }),
    );
    graph.file(reference)
}

fn pose_graph(animation: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Pose.hkx");
    let clip = graph.clip("PoseClip", animation, "looping");
    graph.file(clip)
}

fn pose_clips() -> TestClips {
    clips()
        .with("SharedPose.hkx", constant_clip("SharedPose", 1.0, 4.0))
        .with("RunningPose.hkx", constant_clip("RunningPose", 1.0, 6.0))
}

fn seated_root_x(behaviors: &mut FilesByUnit) -> f32 {
    let mut instance = instance(&swap_root(), &mut pose_clips());
    let report = instance
        .swap_graph(SHARED_SEAT, behaviors, &mut pose_clips())
        .unwrap();
    assert!(report.is_empty(), "{report:?}");
    tick(&mut instance, 0.1);
    root_x(&tick(&mut instance, 0.1))
}

#[test]
fn a_swapped_graph_of_another_unit_builds_the_graph_its_reference_names_in_that_unit() {
    let mut behaviors = FilesByUnit::default()
        .with(SHARED_SEAT, seat_graph())
        .with("Shared\\Behaviors\\Pose.hkx", pose_graph("SharedPose.hkx"));

    assert_eq!(seated_root_x(&mut behaviors), 4.0);
}

#[test]
fn a_swapped_graph_of_another_unit_plays_its_own_units_graph_of_a_name_both_units_hold() {
    let mut behaviors = FilesByUnit::default()
        .with(SHARED_SEAT, seat_graph())
        .with("Shared\\Behaviors\\Pose.hkx", pose_graph("SharedPose.hkx"))
        .with("Behaviors\\Pose.hkx", pose_graph("RunningPose.hkx"));

    assert_eq!(seated_root_x(&mut behaviors), 4.0);
}

const RUNNING_OUTER: &str = "Behaviors\\Outer.hkx";

/// A graph that is only a reference to `behavior_name`, written in `file`.
fn reference_graph(file: &str, behavior_name: &str) -> BehaviorFile {
    let mut graph = Graph::new(file);
    let reference = graph.node(
        "hkbBehaviorReferenceGenerator",
        Some("Reference"),
        json!({ "behaviorName": behavior_name }),
    );
    graph.file(reference)
}

fn outer_clip_graph(animation: &str) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Outer.hkx");
    let clip = graph.clip("OuterClip", animation, "looping");
    graph.file(clip)
}

fn outer_root_x(behaviors: &mut FilesByUnit) -> f32 {
    let mut instance = instance(&swap_root(), &mut pose_clips());
    let report = instance
        .swap_graph(RUNNING_OUTER, behaviors, &mut pose_clips())
        .unwrap();
    assert!(report.is_empty(), "{report:?}");
    tick(&mut instance, 0.1);
    root_x(&tick(&mut instance, 0.1))
}

#[test]
fn a_reference_two_graphs_deep_resolves_in_the_unit_of_the_graph_that_holds_it() {
    let mut behaviors = FilesByUnit::default()
        .with(
            RUNNING_OUTER,
            reference_graph("Behaviors/Outer.hkx", SHARED_SEAT),
        )
        .with(SHARED_SEAT, seat_graph())
        .with("Shared\\Behaviors\\Pose.hkx", pose_graph("SharedPose.hkx"))
        .with("Behaviors\\Pose.hkx", pose_graph("RunningPose.hkx"));

    assert_eq!(outer_root_x(&mut behaviors), 4.0);
}

#[test]
fn a_graph_of_another_unit_named_like_an_enclosing_graph_is_no_reference_cycle() {
    let mut behaviors = FilesByUnit::default()
        .with(
            RUNNING_OUTER,
            reference_graph("Behaviors/Outer.hkx", SHARED_SEAT),
        )
        .with(
            SHARED_SEAT,
            reference_graph("Behaviors/Seat.hkx", RUNNING_OUTER),
        )
        .with(
            "Shared\\Behaviors\\Outer.hkx",
            outer_clip_graph("SharedPose.hkx"),
        );

    assert_eq!(outer_root_x(&mut behaviors), 4.0);
}
