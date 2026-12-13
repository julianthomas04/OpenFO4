use super::*;
use crate::anim::behavior::Value;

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
fn entering_a_state_that_is_still_fading_out_restarts_its_clip() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let enter = graph.event("Enter");
    let leave = graph.event("Leave");
    let done = graph.event("Done");
    let raise_clip = graph.clip_with_triggers(
        "RaiseClip",
        "Raise.hkx",
        "singlePlay",
        vec![trigger(0.0, done, true)],
    );
    let rest_clip = graph.clip("RestClip", "Rest.hkx", "looping");
    let fade = graph.blend_effect(1.0, "linear");
    let rest = graph.state("Rest", 0, rest_clip, vec![transition(enter, 1)]);
    let raised = graph.state(
        "Raised",
        1,
        raise_clip,
        vec![transition_with(leave, 0, None, Some(fade), &[])],
    );
    let machine = graph.machine("Arm", &[rest, raised], 0, vec![]);
    let file = graph.file(machine);
    let mut clips = TestClips::default()
        .with("Raise.hkx", constant_clip("Raise", 1.0, 2.0))
        .with("Rest.hkx", constant_clip("Rest", 1.0, 1.0));
    let mut instance = instance(&file, &mut clips);

    tick(&mut instance, 0.1);
    tick_event(&mut instance, 0.5, "Enter");
    tick_event(&mut instance, 0.2, "Leave");
    let reentered = tick_event(&mut instance, 0.6, "Enter");
    assert_eq!(
        event_names(&instance, &reentered),
        Vec::<String>::new(),
        "the clip was not restarted: it went on from where it was when the state was left"
    );
    let finished = tick(&mut instance, 0.6);
    assert_eq!(event_names(&instance, &finished), ["Done"]);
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
    let mut instance = BehaviorInstance::new(Arc::new(behavior), &mut clips);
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
