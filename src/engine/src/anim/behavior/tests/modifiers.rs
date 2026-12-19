use super::*;
use crate::anim::behavior::Value;
use crate::random::test_support::ScriptedRandom;

fn clips() -> TestClips {
    TestClips::default().with("Idle.hkx", constant_clip("Idle", 1.0, 1.0))
}

/// A clip wrapped in a modifier generator running `modifier`.
fn modified(graph: &mut Graph, modifier: i32) -> BehaviorFile {
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let root = graph.modifier_generator(modifier, clip);
    graph.file(root)
}

#[test]
fn a_timer_raises_its_alarm_once_the_time_has_passed() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let alarm = graph.event("Alarm");
    let timer = graph.node(
        "BSTimerModifier",
        Some("Timer"),
        json!({ "enable": true, "alarmTimeSeconds": 0.5, "alarmEvent": { "id": alarm, "payload": null }, "resetAlarm": false }),
    );
    let mut instance = instance(&modified(&mut graph, timer), &mut clips());
    assert_eq!(tick(&mut instance, 0.3).graph_events, Vec::<EventId>::new());
    let output = tick(&mut instance, 0.3);
    assert_eq!(event_names(&instance, &output), ["Alarm"]);
    assert!(
        tick(&mut instance, 1.0).graph_events.is_empty(),
        "fires once without resetAlarm"
    );
}

#[test]
fn an_event_driven_modifier_runs_its_modifier_between_its_events() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let on = graph.event("On");
    let off = graph.event("Off");
    let alarm = graph.event("Alarm");
    let timer = graph.node(
        "BSTimerModifier",
        Some("Timer"),
        json!({ "enable": true, "alarmTimeSeconds": 0.0, "alarmEvent": { "id": alarm, "payload": null }, "resetAlarm": false }),
    );
    let driven = graph.node(
        "hkbEventDrivenModifier",
        Some("Driven"),
        json!({ "enable": true, "modifier": timer, "activateEventId": on, "deactivateEventId": off, "activeByDefault": false }),
    );
    let mut instance = instance(&modified(&mut graph, driven), &mut clips());
    assert_eq!(tick(&mut instance, 0.1).graph_events, Vec::<EventId>::new());
    let output = tick_event(&mut instance, 0.1, "On");
    assert_eq!(event_names(&instance, &output), ["Alarm"]);
    assert_eq!(tick(&mut instance, 0.1).graph_events, Vec::<EventId>::new());
    tick_event(&mut instance, 0.1, "Off");
    let output = tick_event(&mut instance, 0.1, "On");
    assert_eq!(event_names(&instance, &output), ["Alarm"], "re-activated");
}

#[test]
fn evaluate_expression_assigns_variables_and_raises_events_on_rising_edges() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Speed", "real", json!(1.0));
    graph.variable("Doubled", "real", json!(0.0));
    graph.event("Fast");
    let evaluate = graph.node(
        "hkbEvaluateExpressionModifier",
        Some("Eval"),
        json!({ "enable": true, "expressions": [
            { "expression": "Doubled = Speed * 2", "eventMode": "sendOnTrue" },
            { "expression": "Fast = Speed > 3", "eventMode": "sendOnFalseToTrue" }
        ] }),
    );
    let mut instance = instance(&modified(&mut graph, evaluate), &mut clips());
    let doubled = variable(&instance, "Doubled");
    let output = tick(&mut instance, 0.1);
    assert_eq!(output.graph_events, Vec::<EventId>::new());
    assert_eq!(instance.variables().variable(doubled), Value::Real(2.0));

    let output = tick_with(&mut instance, 0.1, "Speed", Value::Real(4.0));
    assert_eq!(event_names(&instance, &output), ["Fast"]);
    assert_eq!(instance.variables().variable(doubled), Value::Real(8.0));
    assert!(
        tick(&mut instance, 0.1).graph_events.is_empty(),
        "only on the rising edge"
    );
}

#[test]
fn evaluate_expression_assigns_through_the_indices_when_the_text_has_no_assignment() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Speed", "real", json!(1.5));
    let half = graph.variable("Half", "real", json!(0.0));
    let moving = graph.event("Moving");
    let evaluate = graph.node(
        "hkbEvaluateExpressionModifier",
        Some("Eval"),
        json!({ "enable": true, "expressions": [
            { "expression": "Speed / 2", "assignmentVariableIndex": half, "assignmentEventIndex": -1, "eventMode": "sendOnTrue" },
            { "expression": "Speed > 1", "assignmentVariableIndex": -1, "assignmentEventIndex": moving, "eventMode": "sendOnce" }
        ] }),
    );
    let mut instance = instance(&modified(&mut graph, evaluate), &mut clips());
    let output = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &output), ["Moving"]);
    let half = variable(&instance, "Half");
    assert_eq!(instance.variables().variable(half), Value::Real(0.75));
    assert_eq!(
        tick(&mut instance, 0.1).graph_events,
        Vec::<EventId>::new(),
        "sendOnce"
    );
}

/// States `A` and `B`; `A`'s generator runs `modifier`; event `Go` switches to `B`.
fn modifier_in_state_a(graph: &mut Graph, modifier: i32) -> BehaviorFile {
    let go = graph.event("Go");
    let a_clip = graph.clip("AClip", "Idle.hkx", "looping");
    let b_clip = graph.clip("BClip", "Idle.hkx", "looping");
    let a_generator = graph.modifier_generator(modifier, a_clip);
    let a = graph.state("A", 0, a_generator, vec![transition(go, 1)]);
    let b = graph.state("B", 1, b_clip, vec![]);
    let machine = graph.machine("Machine", &[a, b], 0, vec![]);
    graph.file(machine)
}

#[test]
fn is_active_writes_its_bound_variable_while_active() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let flag = graph.variable("InA", "bool", json!(false));
    let is_active = graph.node(
        "BSIsActiveModifier",
        Some("IsActive"),
        json!({ "enable": true, "bIsActive0": false, "bInvertActive0": false, "bIsActive1": false, "bInvertActive1": false,
                "bIsActive2": false, "bInvertActive2": false, "bIsActive3": false, "bInvertActive3": false,
                "bIsActive4": false, "bInvertActive4": false }),
    );
    graph.bind(is_active, "bIsActive0", flag);
    let mut instance = instance(&modifier_in_state_a(&mut graph, is_active), &mut clips());
    let in_a = variable(&instance, "InA");
    tick(&mut instance, 0.1);
    assert_eq!(instance.variables().variable(in_a), Value::Bool(true));
    tick_event(&mut instance, 0.1, "Go");
    assert_eq!(instance.variables().variable(in_a), Value::Bool(false));
}

#[test]
fn event_on_deactivate_fires_when_its_state_is_left() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let left = graph.event("LeftA");
    let on_deactivate = graph.node(
        "BSEventOnDeactivateModifier",
        Some("OnLeave"),
        json!({ "enable": true, "event": { "id": left, "payload": null } }),
    );
    let mut instance = instance(
        &modifier_in_state_a(&mut graph, on_deactivate),
        &mut clips(),
    );
    assert_eq!(tick(&mut instance, 0.1).graph_events, Vec::<EventId>::new());
    let output = tick_event(&mut instance, 0.1, "Go");
    assert_eq!(event_names(&instance, &output), ["LeftA"]);
}

#[test]
fn modify_once_assigns_variables_on_activation() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let target = graph.variable("Stance", "int32", json!(0));
    let assign = graph.node(
        "BSAssignVariablesModifier",
        Some("Assign"),
        json!({ "enable": true, "floatValue1": 0.0, "floatValue2": 0.0, "floatValue3": 0.0, "floatValue4": 0.0,
                "intValue1": 3, "intValue2": 0, "intValue3": 0, "intValue4": 0 }),
    );
    graph.bind(assign, "intVariable1", target);
    let once = graph.node(
        "BSModifyOnceModifier",
        Some("Once"),
        json!({ "enable": true, "onActivateModifier": assign, "onDeactivateModifier": null }),
    );
    let mut instance = instance(&modified(&mut graph, once), &mut clips());
    let stance = variable(&instance, "Stance");
    tick(&mut instance, 0.1);
    assert_eq!(instance.variables().variable(stance), Value::Int(3));
    let reset = instance.tick(0.1, &[(stance, Value::Int(0))], &[]).unwrap();
    assert_eq!(reset.graph_events, Vec::<EventId>::new());
    assert_eq!(
        instance.variables().variable(stance),
        Value::Int(0),
        "assigned once, not every tick"
    );
}

#[test]
fn a_write_of_the_wrong_kind_fails_the_tick_without_applying_anything() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Speed", "real", json!(1.0));
    graph.variable("Flag", "bool", json!(false));
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let mut instance = instance(&graph.file(clip), &mut clips());
    let speed = variable(&instance, "Speed");
    let flag = variable(&instance, "Flag");
    let result = instance.tick(
        0.1,
        &[(speed, Value::Real(5.0)), (flag, Value::Int(1))],
        &[],
    );
    assert!(result.is_err());
    assert_eq!(instance.variables().variable(speed), Value::Real(1.0));
}

#[test]
fn a_non_finite_write_is_rejected_and_changes_nothing() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Speed", "real", json!(1.0));
    let clip = graph.clip("Clip", "Idle.hkx", "looping");
    let mut instance = instance(&graph.file(clip), &mut clips());
    let speed = variable(&instance, "Speed");
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let result = instance.tick(0.1, &[(speed, Value::Real(bad))], &[]);
        assert!(
            matches!(
                result,
                Err(crate::anim::behavior::VariableError::NonFinite { .. })
            ),
            "{bad}: {result:?}"
        );
    }
    assert_eq!(instance.variables().variable(speed), Value::Real(1.0));
}

#[test]
fn a_modifier_runs_once_per_tick_however_many_event_rounds_the_tick_takes() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    graph.variable("Decay", "real", json!(1.0));
    let pulse = graph.event("Pulse");
    let step = graph.event("Step");
    let evaluate = graph.node(
        "hkbEvaluateExpressionModifier",
        Some("Eval"),
        json!({ "enable": true, "expressions": [
            { "expression": "Decay = Decay * 0.5", "assignmentVariableIndex": -1, "assignmentEventIndex": -1, "eventMode": "sendOnTrue" },
            { "expression": "true", "assignmentVariableIndex": -1, "assignmentEventIndex": pulse, "eventMode": "sendOnTrue" }
        ] }),
    );
    let clip = graph.clip_with_triggers(
        "Stepping",
        "Idle.hkx",
        "looping",
        vec![trigger(0.05, step, false)],
    );
    let root = graph.modifier_generator(evaluate, clip);
    let mut instance = instance(&graph.file(root), &mut clips());
    let decay = variable(&instance, "Decay");

    let output = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &output), ["Step", "Pulse"]);
    assert_eq!(instance.variables().variable(decay), Value::Real(0.5));
    let output = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &output), ["Pulse"]);
    assert_eq!(instance.variables().variable(decay), Value::Real(0.25));
}

#[test]
fn a_bound_member_takes_its_variable_once_per_tick_even_when_the_graph_raises_an_event() {
    let mut quiet = instance(
        &counting_level("Behaviors/Test.hkx", None),
        &mut level_clips(),
    );
    let mut pinging = instance(
        &counting_level("Behaviors/Test.hkx", Some(0.25)),
        &mut level_clips(),
    );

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

#[test]
fn a_state_entered_in_an_event_round_takes_its_bound_variables_as_it_starts() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let count = graph.variable("Count", "real", json!(0.0));
    let go = graph.event("Go");
    let waiting_clip = graph.clip_with_triggers(
        "Waiting",
        "Wait.hkx",
        "looping",
        vec![trigger(0.25, go, false)],
    );
    let level = level_blend(&mut graph, count, vec![]);
    let waiting = graph.state("Waiting", 0, waiting_clip, vec![transition(go, 1)]);
    let leveled = graph.state("Leveled", 1, level, vec![]);
    let machine = graph.machine("Machine", &[waiting, leveled], 0, vec![]);
    let root = counting(&mut graph, machine);
    let mut clips = level_clips().with("Wait.hkx", constant_clip("Wait", 1.0, -1.0));
    let mut instance = instance(&graph.file(root), &mut clips);

    let xs: Vec<f32> = (0..5).map(|_| root_x(&tick(&mut instance, 0.1))).collect();

    // `Go` is raised in the third tick, after the counter set `Count` to 3 in its first pass.
    for (x, expected) in xs.into_iter().zip([-1.0, -1.0, 3.0, 3.0, 4.0]) {
        assert_close(x, expected);
    }
}

#[test]
fn a_variable_written_in_an_event_round_reaches_members_already_active_in_the_next_tick() {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let level = graph.variable("Level", "real", json!(0.0));
    let go = graph.event("Go");
    let entered = graph.event("Entered");
    let blend = level_blend(&mut graph, level, vec![trigger(0.25, go, false)]);
    let assign = graph.node(
        "BSAssignVariablesModifier",
        Some("Assign"),
        json!({ "enable": true, "floatValue1": 50.0, "floatValue2": 0.0, "floatValue3": 0.0, "floatValue4": 0.0,
                "intValue1": 0, "intValue2": 0, "intValue3": 0, "intValue4": 0 }),
    );
    graph.bind(assign, "floatVariable1", level);
    let assigning = graph.modifier_generator(assign, blend);
    let low = graph.state("Low", 0, blend, vec![transition(go, 1)]);
    let raised = graph.state("Raised", 1, assigning, vec![]);
    graph.notify_on_enter(raised, entered);
    let machine = graph.machine("Machine", &[low, raised], 0, vec![]);
    let mut instance = instance(&graph.file(machine), &mut level_clips());

    tick(&mut instance, 0.1);
    tick(&mut instance, 0.1);
    let entering = tick(&mut instance, 0.1);
    assert_eq!(event_names(&instance, &entering), ["Go", "Entered"]);
    assert_eq!(entering.path(), ["Raised"]);
    assert_close(root_x(&entering), 0.0);
    assert_close(root_x(&tick(&mut instance, 0.1)), 50.0);
}

fn damped_after_each_update(steps: &[f32]) -> Vec<f32> {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let raw = graph.variable("Raw", "real", json!(10.0));
    let damped = graph.variable("Damped", "real", json!(0.0));
    let damping = graph.node(
        "hkbDampingModifier",
        Some("Damping"),
        json!({ "enable": true, "kP": 0.1, "kI": 0.005, "kD": -0.01, "enableScalarDamping": true, "enableVectorDamping": false, "rawValue": 0.0, "rawVector": [0, 0, 0, 0] }),
    );
    graph.bind(damping, "rawValue", raw);
    graph.bind(damping, "dampedValue", damped);
    let mut instance = instance(&modified(&mut graph, damping), &mut clips());
    let damped = variable(&instance, "Damped");
    steps
        .iter()
        .map(|&dt| {
            tick(&mut instance, dt);
            match instance.variables().variable(damped) {
                Value::Real(value) => value,
                other => panic!("damped value {other:?}"),
            }
        })
        .collect()
}

#[test]
fn the_damping_modifier_gives_the_same_values_after_the_same_number_of_updates_at_any_step() {
    let at_40_fps = damped_after_each_update(&[0.025; 6]);
    let at_30_fps = damped_after_each_update(&[1.0 / 30.0; 6]);
    let at_a_long_step = damped_after_each_update(&[0.5; 6]);

    // Update 1: error 10, error sum 10, error change 10, so 0.1 * 10 + 0.005 * 10 - 0.01 * 10.
    assert_close(at_40_fps[0], 0.95);
    // Update 2: error 9.05, error sum 19.05, error change -0.95.
    assert_close(at_40_fps[1], 0.95 + 0.905 + 0.09525 + 0.0095);
    for (a, b) in at_40_fps.iter().zip(&at_30_fps) {
        assert_close(*a, *b);
    }
    for (a, b) in at_40_fps.iter().zip(&at_a_long_step) {
        assert_close(*a, *b);
    }
}

#[test]
fn the_damping_modifier_does_not_change_on_a_zero_step() {
    let values = damped_after_each_update(&[0.025, 0.0, 0.0, 0.025]);
    let steady = damped_after_each_update(&[0.025, 0.025]);

    assert_eq!(values[1], values[0]);
    assert_eq!(values[2], values[0]);
    assert_close(values[3], steady[1]);
}

/// A clip under a `BSEventEveryNEventsModifier` that raises `Send` on `Check` events, in state
/// `Counting` of a machine that `Leave` switches to `Away` and `Back` returns from.
fn every_n_events(number: i32, minimum: i32, randomize: bool) -> BehaviorFile {
    let mut graph = Graph::new("Behaviors/Test.hkx");
    let check = graph.event("Check");
    let send = graph.event("Send");
    let leave = graph.event("Leave");
    let back = graph.event("Back");
    let counter = graph.node(
        "BSEventEveryNEventsModifier",
        Some("EveryN"),
        json!({
            "enable": true,
            "eventToCheckFor": { "id": check, "payload": null },
            "eventToSend": { "id": send, "payload": null },
            "numberOfEventsBeforeSend": number,
            "minimumNumberOfEventsBeforeSend": minimum,
            "randomizeNumberOfEvents": randomize
        }),
    );
    let counted_clip = graph.clip("Counted", "Idle.hkx", "looping");
    let counted = graph.modifier_generator(counter, counted_clip);
    let away_clip = graph.clip("AwayClip", "Idle.hkx", "looping");
    let states = [
        graph.state("Counting", 0, counted, vec![transition(leave, 1)]),
        graph.state("Away", 1, away_clip, vec![transition(back, 0)]),
    ];
    let machine = graph.machine("Machine", &states, 0, vec![]);
    graph.file(machine)
}

/// How many `Check` events, from the next one on, it takes until the counter raises `Send`;
/// `None` if it has not after `limit`.
fn checks_until_send(instance: &mut BehaviorInstance, limit: usize) -> Option<usize> {
    (1..=limit).find(|_| {
        let output = tick_event(instance, 0.1, "Check");
        event_names(instance, &output).contains(&"Send".to_owned())
    })
}

#[test]
fn an_unrandomized_counter_sends_on_every_nth_event_without_drawing() {
    let file = every_n_events(3, 1, false);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::silent());
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 10), Some(3));
    assert_eq!(checks_until_send(&mut instance, 10), Some(3));
}

#[test]
fn a_randomized_counter_draws_its_threshold_on_activation_and_again_after_each_send() {
    // `below(4)` answers 0 to 3 stand for the thresholds 2 to 5.
    let script = ScriptedRandom::new(&[0, 3, 1], &[]);
    let mut instance = instance_drawing_from(&every_n_events(5, 2, true), &mut clips(), script);
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 10), Some(2));
    assert_eq!(checks_until_send(&mut instance, 10), Some(5));
}

#[test]
fn a_counter_whose_state_is_entered_again_counts_from_zero_to_a_new_draw() {
    let script = ScriptedRandom::new(&[2, 0, 0], &[]);
    let mut instance = instance_drawing_from(&every_n_events(5, 1, true), &mut clips(), script);
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 2), None, "threshold 3");
    tick_event(&mut instance, 0.1, "Leave");
    tick_event(&mut instance, 0.1, "Back");
    assert_eq!(checks_until_send(&mut instance, 1), Some(1), "threshold 1");
}

/// The thresholds a seeded instance's counter draws over `sends` sends.
fn seeded_thresholds(file: &BehaviorFile, seed: u64, sends: usize) -> Vec<Option<usize>> {
    let mut instance = instance_seeded(file, &mut clips(), seed);
    tick(&mut instance, 0.1);
    (0..sends)
        .map(|_| checks_until_send(&mut instance, 10))
        .collect()
}

#[test]
fn a_randomized_counter_draws_the_same_thresholds_from_the_same_seed() {
    let file = every_n_events(5, 1, true);
    let first = seeded_thresholds(&file, 7, 30);
    assert_eq!(seeded_thresholds(&file, 7, 30), first);
    assert_ne!(seeded_thresholds(&file, 8, 30), first, "the seed decides");
}

#[test]
fn a_randomized_counter_draws_every_threshold_from_its_minimum_to_its_number_and_no_other() {
    let file = every_n_events(4, 2, true);
    let drawn: std::collections::BTreeSet<Option<usize>> = (0..5)
        .flat_map(|seed| seeded_thresholds(&file, seed, 30))
        .collect();
    assert_eq!(
        drawn.into_iter().collect::<Vec<_>>(),
        [Some(2), Some(3), Some(4)]
    );
}

#[test]
fn a_randomized_counter_whose_minimum_exceeds_its_number_sends_on_every_nth_event() {
    let file = every_n_events(2, 4, true);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::silent());
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 10), Some(2));
    assert_eq!(checks_until_send(&mut instance, 10), Some(2));
}

#[test]
fn a_randomized_counter_with_a_minimum_below_one_draws_from_one_to_its_number() {
    // `below(3)` answers 0 to 2 stand for the thresholds 1 to 3; a minimum of 0 must not widen it.
    let script = ScriptedRandom::new(&[2, 0], &[]);
    let mut instance = instance_drawing_from(&every_n_events(3, 0, true), &mut clips(), script);
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 10), Some(3));
}

#[test]
fn a_counter_that_waits_for_no_events_sends_on_every_event() {
    let file = every_n_events(0, 0, false);
    let mut instance = instance_drawing_from(&file, &mut clips(), ScriptedRandom::silent());
    tick(&mut instance, 0.1);
    assert_eq!(checks_until_send(&mut instance, 10), Some(1));
    assert_eq!(checks_until_send(&mut instance, 10), Some(1));
}
