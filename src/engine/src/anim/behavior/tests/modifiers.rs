use super::*;
use crate::anim::behavior::Value;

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
