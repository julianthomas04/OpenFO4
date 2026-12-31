use super::*;
use crate::anim::behavior::Value;
use crate::audio::test_support::SharedBuffer;
use crate::random::test_support::ScriptedRandom;

/// States `Idle` (id 0, clip x = 1) and `Walk` (id 1, clip x = 2) with the given transitions.
struct TwoStates {
    graph: Graph,
    idle_clip: i32,
    walk_clip: i32,
}

impl TwoStates {
    fn new() -> Self {
        let mut graph = Graph::new("Behaviors/Test.hkx");
        let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
        let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
        Self {
            graph,
            idle_clip,
            walk_clip,
        }
    }

    fn file(
        mut self,
        idle_transitions: Vec<Json>,
        walk_transitions: Vec<Json>,
        wildcards: Vec<Json>,
    ) -> BehaviorFile {
        let idle = self
            .graph
            .state("Idle", 0, self.idle_clip, idle_transitions);
        let walk = self
            .graph
            .state("Walk", 1, self.walk_clip, walk_transitions);
        let machine = self
            .graph
            .machine("Locomotion", &[idle, walk], 0, wildcards);
        self.graph.file(machine)
    }
}

fn clips() -> TestClips {
    TestClips::default()
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
        .with("Walk.hkx", constant_clip("Walk", 1.0, 2.0))
}

#[test]
fn an_event_switches_to_the_target_state() {
    let mut states = TwoStates::new();
    let go = states.graph.event("Go");
    let back = states.graph.event("Back");
    let file = states.file(vec![transition(go, 1)], vec![transition(back, 0)], vec![]);
    let mut instance = instance(&file, &mut clips());

    let start = tick(&mut instance, 0.1);
    assert_eq!(root_x(&start), 1.0);
    assert_eq!(start.path(), ["Idle"]);

    let walking = tick_event(&mut instance, 0.1, "Go");
    assert_eq!(root_x(&walking), 2.0);
    assert_eq!(walking.path(), ["Walk"]);

    let unchanged = tick_event(&mut instance, 0.1, "Go");
    assert_eq!(unchanged.path(), ["Walk"], "Walk has no transition on Go");
    assert_eq!(tick_event(&mut instance, 0.1, "Back").path(), ["Idle"]);
}

#[test]
fn a_wildcard_transition_applies_from_any_state_but_not_to_itself_by_default() {
    let mut states = TwoStates::new();
    let to_walk = states.graph.event("ToWalk");
    let to_idle = states.graph.event("ToIdle");
    let file = states.file(
        vec![],
        vec![],
        vec![transition(to_walk, 1), transition(to_idle, 0)],
    );
    let mut instance = instance(&file, &mut clips());

    assert_eq!(tick_event(&mut instance, 0.1, "ToWalk").path(), ["Walk"]);
    assert_eq!(tick_event(&mut instance, 0.1, "ToIdle").path(), ["Idle"]);
    assert_eq!(tick_event(&mut instance, 0.1, "ToIdle").path(), ["Idle"]);
}

#[test]
fn a_disabled_transition_never_fires() {
    let mut states = TwoStates::new();
    let go = states.graph.event("Go");
    let file = states.file(
        vec![transition_with(go, 1, None, None, &["disabled"])],
        vec![],
        vec![],
    );
    let mut instance = instance(&file, &mut clips());
    assert_eq!(tick_event(&mut instance, 0.1, "Go").path(), ["Idle"]);
}

#[test]
fn a_condition_gates_an_event_transition() {
    let mut states = TwoStates::new();
    let go = states.graph.event("Go");
    states.graph.variable("Speed", "real", json!(0.0));
    let condition = states.graph.condition("Speed > 0.5");
    let file = states.file(
        vec![transition_with(go, 1, Some(condition), None, &[])],
        vec![],
        vec![],
    );
    let mut instance = instance(&file, &mut clips());

    assert_eq!(tick_event(&mut instance, 0.1, "Go").path(), ["Idle"]);
    let speed = variable(&instance, "Speed");
    let go = event(&instance, "Go");
    let output = instance
        .tick(0.1, &[(speed, Value::Real(1.0))], &[go])
        .unwrap();
    assert_eq!(output.path(), ["Walk"]);
}

#[test]
fn a_condition_without_an_event_fires_as_soon_as_it_holds() {
    let mut states = TwoStates::new();
    states.graph.variable("Speed", "real", json!(0.0));
    let condition = states.graph.condition("Speed > 0.5");
    let file = states.file(
        vec![transition_with(-1, 1, Some(condition), None, &[])],
        vec![],
        vec![],
    );
    let mut instance = instance(&file, &mut clips());

    assert_eq!(tick(&mut instance, 0.1).path(), ["Idle"]);
    assert_eq!(
        tick_with(&mut instance, 0.1, "Speed", Value::Real(0.75)).path(),
        ["Walk"]
    );
}

#[test]
fn a_blending_effect_crossfades_over_its_duration() {
    let mut states = TwoStates::new();
    let go = states.graph.event("Go");
    let effect = states.graph.blend_effect(1.0, "linear");
    let file = states.file(
        vec![transition_with(go, 1, None, Some(effect), &[])],
        vec![],
        vec![],
    );
    let mut instance = instance(&file, &mut clips());

    tick(&mut instance, 0.1);
    assert_close(root_x(&tick_event(&mut instance, 0.25, "Go")), 1.25);
    assert_close(root_x(&tick(&mut instance, 0.5)), 1.75);
    let done = tick(&mut instance, 0.5);
    assert_close(root_x(&done), 2.0);
    assert_eq!(done.path(), ["Walk"]);
}

#[test]
fn a_smooth_blend_eases_in() {
    let mut states = TwoStates::new();
    let go = states.graph.event("Go");
    let effect = states.graph.blend_effect(1.0, "smooth");
    let file = states.file(
        vec![transition_with(go, 1, None, Some(effect), &[])],
        vec![],
        vec![],
    );
    let mut instance = instance(&file, &mut clips());

    tick(&mut instance, 0.1);
    let smooth_quarter = 0.25 * 0.25 * (3.0 - 0.5);
    assert_close(
        root_x(&tick_event(&mut instance, 0.25, "Go")),
        1.0 + smooth_quarter,
    );
}

#[test]
fn a_clip_trigger_raises_an_event_that_drives_a_transition_in_the_same_tick() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let done = graph.event("Done");
    let attack_clip = graph.clip_with_triggers(
        "AttackClip",
        "Attack.hkx",
        "singlePlay",
        vec![trigger(0.0, done, true)],
    );
    let idle_clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let attack = graph.state("Attack", 0, attack_clip, vec![transition(done, 1)]);
    let idle = graph.state("Idle", 1, idle_clip, vec![]);
    let machine = graph.machine("Combat", &[attack, idle], 0, vec![]);
    let file = graph.file(machine);
    let mut clips = TestClips::default()
        .with("Attack.hkx", constant_clip("Attack", 1.0, 3.0))
        .with("Idle.hkx", constant_clip("Idle", 1.0, 1.0));
    let mut instance = instance(&file, &mut clips);

    let midway = tick(&mut instance, 0.5);
    assert_eq!(midway.path(), ["Attack"]);
    assert_eq!(midway.graph_events, Vec::<EventId>::new());

    let finished = tick(&mut instance, 0.6);
    assert_eq!(event_names(&instance, &finished), ["Done"]);
    assert_eq!(finished.path(), ["Idle"]);
    assert_eq!(root_x(&finished), 1.0);
}

#[test]
fn a_start_state_bound_to_a_variable_is_read_on_activation() {
    let mut states = TwoStates::new();
    let start = states.graph.variable("StartState", "int32", json!(1));
    let idle = states.graph.state("Idle", 0, states.idle_clip, vec![]);
    let walk = states.graph.state("Walk", 1, states.walk_clip, vec![]);
    let machine = states.graph.machine("Locomotion", &[idle, walk], 0, vec![]);
    states.graph.bind(machine, "startStateId", start);
    let file = states.graph.file(machine);
    let mut instance = instance(&file, &mut clips());
    assert_eq!(tick(&mut instance, 0.1).path(), ["Walk"]);
}

#[test]
fn a_machine_in_sync_start_mode_starts_in_the_state_its_sync_variable_names() {
    let mut states = TwoStates::new();
    let sync = states.graph.variable("iIsInSneak", "int32", json!(1));
    let idle = states.graph.state("Idle", 0, states.idle_clip, vec![]);
    let walk = states.graph.state("Walk", 1, states.walk_clip, vec![]);
    let machine = states.graph.machine("Stance", &[idle, walk], 0, vec![]);
    states.graph.sync_start_state(machine, sync);
    let file = states.graph.file(machine);
    let mut instance = instance(&file, &mut clips());
    assert_eq!(tick(&mut instance, 0.1).path(), ["Walk"]);
}

#[test]
fn a_start_state_id_that_names_no_state_starts_the_first_state_and_warns_once() {
    const UNKNOWN_START_STATE_ID: i32 = 7;
    let mut states = TwoStates::new();
    let idle = states.graph.state("Idle", 0, states.idle_clip, vec![]);
    let walk = states.graph.state("Walk", 1, states.walk_clip, vec![]);
    let machine = states
        .graph
        .machine("Locomotion", &[idle, walk], UNKNOWN_START_STATE_ID, vec![]);
    let file = states.graph.file(machine);
    let log = SharedBuffer::default();
    let guard = log.capture("warn");
    let mut instance = instance(&file, &mut clips());

    let first = tick(&mut instance, 0.1);
    tick(&mut instance, 0.1);

    drop(guard);
    assert_eq!(first.path(), ["Idle"]);
    let logged = log.drain();
    assert_eq!(
        logged
            .matches("start state id 7 does not exist; starting with the first state")
            .count(),
        1,
        "{logged}"
    );
}

#[test]
fn a_machine_under_a_modifier_generator_reports_its_state_path() {
    let mut states = TwoStates::new();
    let alarm = states.graph.event("Alarm");
    let timer = states.graph.node(
        "BSTimerModifier",
        Some("Timer"),
        json!({ "enable": true, "alarmTimeSeconds": 0.5, "alarmEvent": { "id": alarm, "payload": null }, "resetAlarm": false }),
    );
    let idle = states.graph.state("Idle", 0, states.idle_clip, vec![]);
    let walk = states.graph.state("Walk", 1, states.walk_clip, vec![]);
    let machine = states.graph.machine("Locomotion", &[idle, walk], 1, vec![]);
    let root = states.graph.modifier_generator(timer, machine);
    let file = states.graph.file(root);
    let mut instance = instance(&file, &mut clips());

    let output = tick(&mut instance, 0.1);

    assert_eq!(output.path(), ["Walk"]);
    assert_eq!(root_x(&output), 2.0);
}
#[test]
fn looping_clip_time_wraps_and_single_play_holds_the_end() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let looping = graph.clip("Loop", "Ramp.hkx", "looping");
    let file = graph.file(looping);
    let mut clips = TestClips::default().with("Ramp.hkx", ramp_clip("Ramp", 1.0));
    let mut looping = instance(&file, &mut clips);
    tick(&mut looping, 0.0);
    assert_close(root_x(&tick(&mut looping, 0.075)), 0.075);
    for _ in 0..13 {
        tick(&mut looping, 0.075);
    }
    assert_close(root_x(&tick(&mut looping, 0.0)), 0.05);

    let mut graph = Graph::new("Behaviors/Test.hkx");
    let single = graph.clip("Once", "Ramp.hkx", "singlePlay");
    let file = graph.file(single);
    let mut single = instance(&file, &mut clips);
    for _ in 0..20 {
        tick(&mut single, 0.075);
    }
    assert_close(root_x(&tick(&mut single, 0.075)), 1.0);
}

#[test]
fn ping_pong_reverses_at_each_end() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("PingPong", "Ramp.hkx", "pingPong");
    let file = graph.file(clip);
    let mut clips = TestClips::default().with("Ramp.hkx", ramp_clip("Ramp", 1.0));
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    for _ in 0..12 {
        tick(&mut instance, 0.1);
    }
    assert_close(root_x(&tick(&mut instance, 0.0)), 0.8);
}

/// `Walk` and `Run` loop with a footstep at every 0.1 s; `Go` cross-fades from `Walk` to `Run`.
fn footstep_crossfade(event_mode: &str) -> (BehaviorFile, TestClips) {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let go = graph.event("Go");
    let effect = graph.blend_effect_with(1.0, "linear", event_mode);
    let walk_clip = graph.clip("WalkClip", "Walk.hkx", "looping");
    let run_clip = graph.clip("RunClip", "Run.hkx", "looping");
    let walk = graph.state(
        "Walk",
        0,
        walk_clip,
        vec![transition_with(go, 1, None, Some(effect), &[])],
    );
    let run = graph.state("Run", 1, run_clip, vec![]);
    let machine = graph.machine("Move", &[walk, run], 0, vec![]);
    let steps = |name: &str| {
        let markers = (1..=10)
            .map(|step| marker(step as f32 * 0.1 - 0.05, "Step"))
            .collect();
        clip_on(name, 1.0, &[("Root", 1.0)], markers)
    };
    let clips = TestClips::default()
        .with("Walk.hkx", steps("Walk"))
        .with("Run.hkx", steps("Run"));
    (graph.file(machine), clips)
}

fn annotating_clips(output: &AnimOutput) -> Vec<&str> {
    output
        .annotations
        .iter()
        .map(|annotation| annotation.clip.as_str())
        .collect()
}

#[test]
fn process_all_lets_both_sides_of_a_crossfade_annotate() {
    let (file, mut clips) = footstep_crossfade("processAll");
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    assert_eq!(
        annotating_clips(&tick_event(&mut instance, 0.1, "Go")),
        ["Walk", "Run"]
    );
}

#[test]
fn default_event_mode_follows_the_project() {
    let (file, mut clips) = footstep_crossfade("default");
    let project: crate::anim::behavior::format::ProjectFile = serde_json::from_value(json!({
        "schema": 1, "file": "Test.hkx", "characters": [], "behaviors": [], "defaultEventMode": "processAll"
    }))
    .unwrap();
    let behavior = compile(
        &file,
        None,
        Some(&project),
        &skeleton(),
        &mut TestBehaviors::default(),
    )
    .unwrap();
    let mut instance = BehaviorInstance::new(Arc::new(behavior), 1, &mut clips);
    tick(&mut instance, 0.0);
    assert_eq!(
        annotating_clips(&tick_event(&mut instance, 0.1, "Go")),
        ["Walk", "Run"]
    );
}

#[test]
fn default_event_mode_without_a_project_ignores_the_state_being_left() {
    let (file, mut clips) = footstep_crossfade("default");
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    assert_eq!(
        annotating_clips(&tick_event(&mut instance, 0.1, "Go")),
        ["Run"]
    );
}

#[test]
fn ignore_from_generator_silences_the_state_being_left() {
    let (file, mut clips) = footstep_crossfade("ignoreFromGenerator");
    let mut instance = instance(&file, &mut clips);
    tick(&mut instance, 0.0);
    assert_eq!(
        annotating_clips(&tick_event(&mut instance, 0.1, "Go")),
        ["Run"]
    );
}

/// One state playing a 2 s ramp (x = clip time) in `clip_mode`, raising `Mark` at 0.45 s. `Again`
/// enters the state again from itself, over 0.25 s on a linear curve, as `self_mode` says.
/// Started and played to 0.3 s.
fn ramp_entered_again(clip_mode: &str, self_mode: &str, event_mode: &str) -> BehaviorInstance {
    ramp_entered_again_over(0.25, clip_mode, self_mode, event_mode)
}

/// [`ramp_entered_again`] with the self-transition's blend lasting `blend_seconds`.
fn ramp_entered_again_over(
    blend_seconds: f32,
    clip_mode: &str,
    self_mode: &str,
    event_mode: &str,
) -> BehaviorInstance {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let again = graph.event("Again");
    let mark = graph.event("Mark");
    let ramp = graph.clip_with_triggers(
        "Ramp",
        "Ramp.hkx",
        clip_mode,
        vec![trigger(0.45, mark, false)],
    );
    let effect = graph.self_transition_effect(blend_seconds, "linear", event_mode, self_mode);
    let state = graph.state("Playing", 0, ramp, vec![]);
    let machine = graph.machine(
        "Machine",
        &[state],
        0,
        vec![transition_with(
            again,
            0,
            None,
            Some(effect),
            &["allowSelfTransitionByTransitionFromAnyState"],
        )],
    );
    let mut clips = TestClips::default().with("Ramp.hkx", ramp_clip("Ramp", 2.0));
    let mut instance = instance(&graph.file(machine), &mut clips);
    tick(&mut instance, 0.0);
    for _ in 0..3 {
        tick(&mut instance, 0.1);
    }
    instance
}

#[test]
fn a_blending_self_transition_fades_from_the_running_instance_into_a_restarted_one() {
    let mut instance = ramp_entered_again("looping", "blend", "default");

    // The running ramp plays on (0.4, 0.5) under the restarted one (0.1, 0.2), whose weight
    // rises 0.4, 0.8, 1.
    assert_close(
        root_x(&tick_event(&mut instance, 0.1, "Again")),
        0.6 * 0.4 + 0.4 * 0.1,
    );
    assert_close(root_x(&tick(&mut instance, 0.1)), 0.2 * 0.5 + 0.8 * 0.2);
    assert_close(root_x(&tick(&mut instance, 0.1)), 0.3);
    assert_close(root_x(&tick(&mut instance, 0.1)), 0.4);
}

#[test]
fn an_acyclic_state_blends_into_itself_under_continue_if_cyclic_blend_if_acyclic() {
    let mut instance =
        ramp_entered_again("singlePlay", "continueIfCyclicBlendIfAcyclic", "default");
    assert_close(
        root_x(&tick_event(&mut instance, 0.1, "Again")),
        0.6 * 0.4 + 0.4 * 0.1,
    );
}

#[test]
fn a_cyclic_state_plays_on_under_continue_if_cyclic_blend_if_acyclic() {
    let mut instance = ramp_entered_again("looping", "continueIfCyclicBlendIfAcyclic", "default");
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Again")), 0.4);
}

/// The instance a blending self-transition leaves ends when its fade does, and raises what it
/// raises as it ends then.
#[test]
fn the_instance_a_blending_self_transition_leaves_ends_with_its_fade() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let again = graph.event("Again");
    let left = graph.event("Left");
    let ramp = graph.clip("Ramp", "Ramp.hkx", "looping");
    let on_leave = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnLeave"),
        json!({ "enable": true, "event": { "id": left, "payload": null } }),
    );
    let leaving_ramp = graph.modifier_generator(on_leave, ramp);
    let effect = graph.self_transition_effect(0.25, "linear", "default", "blend");
    let state = graph.state("Playing", 0, leaving_ramp, vec![]);
    let machine = graph.machine(
        "Machine",
        &[state],
        0,
        vec![transition_with(
            again,
            0,
            None,
            Some(effect),
            &["allowSelfTransitionByTransitionFromAnyState"],
        )],
    );
    let mut clips = TestClips::default().with("Ramp.hkx", ramp_clip("Ramp", 2.0));
    let mut instance = instance(&graph.file(machine), &mut clips);
    tick(&mut instance, 0.0);

    let mut left_per_tick = Vec::new();
    let output = tick_event(&mut instance, 0.1, "Again");
    left_per_tick.push(event_names(&instance, &output));
    for _ in 0..2 {
        let output = tick(&mut instance, 0.1);
        left_per_tick.push(event_names(&instance, &output));
    }
    assert_eq!(left_per_tick, [vec![], vec![], vec!["Left"]]);
}

#[test]
fn a_continuing_self_transition_plays_the_state_on() {
    let mut instance = ramp_entered_again("looping", "continue", "default");
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Again")), 0.4);
    assert_close(root_x(&tick(&mut instance, 0.1)), 0.5);
}

/// A state of `Outer` holding the machine `Inner`: `Ready` (x = 1) goes to `Firing` (x = 9) on
/// `Fire` and back on `Stop`. `Again` enters the state again from itself over 0.25 s on a linear
/// curve, with a blend.
fn firing_entered_again() -> BehaviorInstance {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let again = graph.event("Again");
    let fire = graph.event("Fire");
    let stop = graph.event("Stop");
    let ready_clip = graph.clip("ReadyClip", "Ready.hkx", "looping");
    let firing_clip = graph.clip("FiringClip", "Firing.hkx", "looping");
    let ready = graph.state("Ready", 0, ready_clip, vec![transition(fire, 1)]);
    let firing = graph.state("Firing", 1, firing_clip, vec![transition(stop, 0)]);
    let inner = graph.machine("Inner", &[ready, firing], 0, vec![]);
    let effect = graph.self_transition_effect(0.25, "linear", "default", "blend");
    let weapon = graph.state(
        "Weapon",
        0,
        inner,
        vec![transition_with(again, 0, None, Some(effect), &[])],
    );
    let outer = graph.machine("Outer", &[weapon], 0, vec![]);
    let mut clips = TestClips::default()
        .with("Ready.hkx", constant_clip("Ready", 1.0, 1.0))
        .with("Firing.hkx", constant_clip("Firing", 1.0, 9.0));
    let mut instance = instance(&graph.file(outer), &mut clips);
    tick(&mut instance, 0.0);
    instance
}

/// The instance a blending self-transition leaves keeps receiving events: a `Stop` during the
/// fade takes both of the machine's instances back to `Ready`.
#[test]
fn the_instance_a_blending_self_transition_leaves_receives_events_during_the_fade() {
    let mut instance = firing_entered_again();
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Fire")), 9.0);
    assert_close(
        root_x(&tick_event(&mut instance, 0.1, "Again")),
        0.6 * 9.0 + 0.4 * 1.0,
    );
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Stop")), 1.0);
}

/// Leaving a machine ends the instances it set aside as well as its own: both raise `Left` as
/// they end.
#[test]
fn leaving_a_machine_ends_the_instances_it_set_aside() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let again = graph.event("Again");
    let leave = graph.event("Leave");
    let left = graph.event("Left");
    let ramp = graph.clip("Ramp", "Ramp.hkx", "looping");
    let on_leave = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnLeave"),
        json!({ "enable": true, "event": { "id": left, "payload": null } }),
    );
    let leaving_ramp = graph.modifier_generator(on_leave, ramp);
    let effect = graph.self_transition_effect(0.25, "linear", "default", "blend");
    let playing = graph.state("Playing", 0, leaving_ramp, vec![]);
    let inner = graph.machine(
        "Inner",
        &[playing],
        0,
        vec![transition_with(
            again,
            0,
            None,
            Some(effect),
            &["allowSelfTransitionByTransitionFromAnyState"],
        )],
    );
    let home = graph.state("Home", 0, inner, vec![transition(leave, 1)]);
    let away_clip = graph.clip("AwayClip", "Ramp.hkx", "looping");
    let away = graph.state("Away", 1, away_clip, vec![]);
    let outer = graph.machine("Outer", &[home, away], 0, vec![]);
    let mut clips = TestClips::default().with("Ramp.hkx", ramp_clip("Ramp", 2.0));
    let mut instance = instance(&graph.file(outer), &mut clips);
    tick(&mut instance, 0.0);
    tick_event(&mut instance, 0.1, "Again");

    let output = tick_event(&mut instance, 0.1, "Leave");
    assert_eq!(event_names(&instance, &output), ["Left", "Left"]);
}

/// A blend over no time has no running instance to fade out of.
#[test]
fn a_blending_self_transition_over_no_time_restarts_the_state_at_once() {
    let mut instance = ramp_entered_again_over(0.0, "looping", "blend", "default");
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Again")), 0.1);
    assert_close(root_x(&tick(&mut instance, 0.1)), 0.2);
}

#[test]
fn a_resetting_self_transition_restarts_the_state_at_once() {
    let mut instance = ramp_entered_again("looping", "reset", "default");
    assert_close(root_x(&tick_event(&mut instance, 0.1, "Again")), 0.1);
}

/// How often `Mark` is raised from `Again` until the restarted ramp has passed it.
fn marks_after_entering_again(event_mode: &str) -> usize {
    let mut instance = ramp_entered_again("looping", "blend", event_mode);
    let mut outputs = vec![tick_event(&mut instance, 0.1, "Again")];
    outputs.extend((0..5).map(|_| tick(&mut instance, 0.1)));
    outputs
        .iter()
        .flat_map(|output| event_names(&instance, output))
        .filter(|name| name == "Mark")
        .count()
}

#[test]
fn the_instance_a_self_transition_leaves_raises_events_only_as_the_event_mode_allows() {
    // The running ramp passes 0.45 s while it fades out, the restarted one later.
    assert_eq!(marks_after_entering_again("ignoreFromGenerator"), 1);
    assert_eq!(marks_after_entering_again("processAll"), 2);
}

/// The idle fidget machine of the first-person gun graph in miniature: four states with the
/// probabilities `A` 1, `B` 0.2, `C` 0.2 and `D` 0, starting at `startStateId` `D`. It sits in the
/// `Active` state of a parent that `Leave` and `Return` switch out of and back into, so every
/// `Return` activates the machine again.
fn fidget_machine(random_start: bool, probabilities: [f32; 4]) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let leave = graph.event("Leave");
    let back = graph.event("Return");
    let clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let states: Vec<i32> = ["A", "B", "C", "D"]
        .iter()
        .zip(probabilities)
        .enumerate()
        .map(|(id, (name, probability))| {
            let state = graph.state(name, id as i32, clip, vec![]);
            graph.set_probability(state, probability);
            state
        })
        .collect();
    let fidgets = graph.machine("Fidgets", &states, 3, vec![]);
    if random_start {
        graph.random_start_state(fidgets);
    }
    let away_clip = graph.clip("AwayClip", "Walk.hkx", "looping");
    let active = graph.state("Active", 0, fidgets, vec![transition(leave, 1)]);
    let away = graph.state("Away", 1, away_clip, vec![transition(back, 0)]);
    let parent = graph.machine("Parent", &[active, away], 0, vec![]);
    graph.file(parent)
}

const FIDGET_WEIGHTS: [f32; 4] = [1.0, 0.2, 0.2, 0.0];

/// The state the fidget machine starts in on its next activation.
fn next_fidget_start(instance: &mut BehaviorInstance) -> String {
    tick_event(instance, 0.1, "Leave");
    let output = tick_event(instance, 0.1, "Return");
    assert_eq!(output.path().first(), Some(&"Active"));
    output.path().last().unwrap().to_string()
}

#[test]
fn a_random_start_draws_the_state_by_the_probabilities() {
    // The weights add up to 1.4: A owns [0, 1), B [1, 1.2), C [1.2, 1.4); D owns nothing.
    let draws = [
        (0.0, "A"),
        (0.7, "A"),
        (0.7142, "A"),
        (0.7143, "B"),
        (0.85, "B"),
        (0.8572, "C"),
        (0.9999, "C"),
    ];
    for (unit, expected) in draws {
        let file = fidget_machine(true, FIDGET_WEIGHTS);
        let mut instance =
            instance_drawing_from(&file, &mut clips(), ScriptedRandom::new(&[], &[unit]));
        let started = tick(&mut instance, 0.0);
        assert_eq!(started.path(), ["Active", expected], "draw {unit}");
    }
}

#[test]
fn a_random_start_never_draws_a_state_without_probability_or_a_disabled_one() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let clip = graph.clip("IdleClip", "Idle.hkx", "looping");
    let never = graph.state("Never", 0, clip, vec![]);
    graph.set_probability(never, 0.0);
    let disabled = graph.state("Disabled", 1, clip, vec![]);
    graph.disable_state(disabled);
    let only = graph.state("Only", 2, clip, vec![]);
    let machine = graph.machine("Fidgets", &[never, disabled, only], 0, vec![]);
    graph.random_start_state(machine);
    let file = graph.file(machine);
    for unit in [0.0, 0.5, 0.9999] {
        let mut instance =
            instance_drawing_from(&file, &mut clips(), ScriptedRandom::new(&[], &[unit]));
        assert_eq!(tick(&mut instance, 0.0).path(), ["Only"], "draw {unit}");
    }
}

#[test]
fn every_activation_draws_again() {
    let file = fidget_machine(true, FIDGET_WEIGHTS);
    let script = ScriptedRandom::new(&[], &[0.0, 0.8, 0.9, 0.1]);
    let mut instance = instance_drawing_from(&file, &mut clips(), script);
    assert_eq!(tick(&mut instance, 0.0).path(), ["Active", "A"]);
    assert_eq!(next_fidget_start(&mut instance), "B");
    assert_eq!(next_fidget_start(&mut instance), "C");
    assert_eq!(next_fidget_start(&mut instance), "A");
}

#[test]
fn the_starts_follow_the_probabilities_over_many_activations() {
    const ACTIVATIONS: usize = 10_000;
    // Five standard deviations of the largest share (A at 5/7): 5 * sqrt(p * (1 - p) / n).
    const BOUND: f64 = 0.0225;
    let file = fidget_machine(true, FIDGET_WEIGHTS);
    let mut instance = instance_seeded(&file, &mut clips(), 20_241_214);
    let mut counts = std::collections::BTreeMap::new();
    for _ in 0..ACTIVATIONS {
        *counts
            .entry(next_fidget_start(&mut instance))
            .or_insert(0usize) += 1;
    }
    let share = |name: &str| counts.get(name).copied().unwrap_or(0) as f64 / ACTIVATIONS as f64;
    for (name, expected) in [("A", 1.0 / 1.4), ("B", 0.2 / 1.4), ("C", 0.2 / 1.4)] {
        assert!(
            (share(name) - expected).abs() < BOUND,
            "{name}: {} against {expected}",
            share(name)
        );
    }
    assert_eq!(share("D"), 0.0, "D has no probability");
}

#[test]
fn equal_seeds_draw_equal_sequences_and_other_seeds_other_ones() {
    let file = fidget_machine(true, FIDGET_WEIGHTS);
    let sequence = |seed| {
        let mut instance = instance_seeded(&file, &mut clips(), seed);
        (0..200)
            .map(|_| next_fidget_start(&mut instance))
            .collect::<Vec<_>>()
    };
    assert_eq!(sequence(3), sequence(3));
    assert_ne!(sequence(3), sequence(4));
}

#[test]
fn a_machine_without_the_random_mode_starts_in_its_start_state_without_drawing() {
    let file = fidget_machine(false, FIDGET_WEIGHTS);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::silent());
    assert_eq!(tick(&mut instance, 0.0).path(), ["Active", "D"]);
    assert_eq!(next_fidget_start(&mut instance), "D");
}

#[test]
fn a_random_machine_whose_states_all_lack_probability_starts_in_its_start_state() {
    let file = fidget_machine(true, [0.0; 4]);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::silent());
    assert_eq!(tick(&mut instance, 0.0).path(), ["Active", "D"]);
}

#[test]
fn a_draw_on_the_edge_between_two_weights_belongs_to_the_later_state() {
    // Weights 1 and 1: A owns [0, 1) of the scaled draw, B [1, 2); 0.5 scales to exactly 1.
    let file = fidget_machine(true, [1.0, 1.0, 0.0, 0.0]);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::new(&[], &[0.5]));
    assert_eq!(tick(&mut instance, 0.0).path(), ["Active", "B"]);
}

#[test]
fn a_draw_that_rounding_leaves_past_every_weight_starts_the_last_weighted_state() {
    // In f32, the largest draw scaled by 1.8 and reduced by 0.3 and 0.9 stays at the last weight 0.6.
    let largest_unit = 1.0 - 1.0 / (1u32 << 24) as f32;
    let file = fidget_machine(true, [0.3, 0.9, 0.6, 0.0]);
    let mut instance = instance_drawing_from(
        &file,
        &mut clips(),
        ScriptedRandom::new(&[], &[largest_unit]),
    );
    assert_eq!(tick(&mut instance, 0.0).path(), ["Active", "C"]);
}

fn left_on(instance: &BehaviorInstance, name: &str) -> bool {
    instance.in_state_left_on(event(instance, name))
}

#[test]
fn a_state_is_left_on_an_event_its_own_transition_or_a_wildcard_takes() {
    let mut states = TwoStates::new();
    let own = states.graph.event("Own");
    let wildcard = states.graph.event("Wildcard");
    states.graph.event("Unlisted");
    let file = states.file(
        vec![transition(own, 1)],
        vec![],
        vec![transition(wildcard, 1)],
    );
    let mut instance = instance(&file, &mut clips());
    tick(&mut instance, 0.1);

    assert!(left_on(&instance, "Own"));
    assert!(left_on(&instance, "Wildcard"));
    assert!(!left_on(&instance, "Unlisted"));
}

#[test]
fn a_wildcard_into_the_state_already_current_does_not_count_as_leaving_it() {
    let mut states = TwoStates::new();
    let to_idle = states.graph.event("ToIdle");
    let to_walk = states.graph.event("ToWalk");
    let file = states.file(
        vec![],
        vec![],
        vec![transition(to_idle, 0), transition(to_walk, 1)],
    );
    let mut instance = instance(&file, &mut clips());
    tick(&mut instance, 0.1);

    assert!(!left_on(&instance, "ToIdle"), "Idle is the current state");
    assert!(left_on(&instance, "ToWalk"));
}

#[test]
fn a_wildcard_into_itself_counts_when_it_allows_a_self_transition() {
    let mut states = TwoStates::new();
    let again = states.graph.event("Again");
    let allowing = transition_with(
        again,
        0,
        None,
        None,
        &["allowSelfTransitionByTransitionFromAnyState"],
    );
    let file = states.file(vec![], vec![], vec![allowing]);
    let mut instance = instance(&file, &mut clips());
    tick(&mut instance, 0.1);

    assert!(left_on(&instance, "Again"));
}

#[test]
fn a_wildcard_into_a_disabled_state_does_not_count() {
    let TwoStates {
        mut graph,
        idle_clip,
        walk_clip,
    } = TwoStates::new();
    let to_walk = graph.event("ToWalk");
    let idle = graph.state("Idle", 0, idle_clip, vec![]);
    let walk = graph.state("Walk", 1, walk_clip, vec![]);
    graph.disable_state(walk);
    let machine = graph.machine("Locomotion", &[idle, walk], 0, vec![transition(to_walk, 1)]);
    let mut instance = instance(&graph.file(machine), &mut clips());
    tick(&mut instance, 0.1);

    assert!(!left_on(&instance, "ToWalk"));
}

#[test]
fn an_own_transition_into_a_disabled_or_missing_state_does_not_count() {
    let TwoStates {
        mut graph,
        idle_clip,
        walk_clip,
    } = TwoStates::new();
    let to_walk = graph.event("ToWalk");
    let to_nowhere = graph.event("ToNowhere");
    let idle = graph.state(
        "Idle",
        0,
        idle_clip,
        vec![transition(to_walk, 1), transition(to_nowhere, 7)],
    );
    let walk = graph.state("Walk", 1, walk_clip, vec![]);
    graph.disable_state(walk);
    let machine = graph.machine("Locomotion", &[idle, walk], 0, vec![]);
    let mut instance = instance(&graph.file(machine), &mut clips());
    tick(&mut instance, 0.1);

    assert!(!left_on(&instance, "ToWalk"));
    assert!(!left_on(&instance, "ToNowhere"));
}
