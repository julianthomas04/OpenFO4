//! The clock scope: while it is set, only the stacks of the game start sleep on the clock, the
//! stacks they spawn by script means included, and no timer advances.

use crate::papyrus::PropertyInput;
use crate::papyrus::opcode::Opcode;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{
    FunctionBuilder, ObjectBuilder, float, func, id, int, none, script, string,
};
use crate::papyrus::test_vm::{FunctionExt, Harness, harness, identity, traces, wait};

const START: &str = "start";
const OTHER: &str = "other";
const EVENT: &str = "Sender_Ping";

fn scope_to(harness: &mut Harness, keys: &[&str]) {
    let forms: Vec<_> = keys.iter().map(|key| identity(key)).collect();
    harness.vm.set_clock_scope(Some(&forms));
}

fn lift_scope(harness: &mut Harness) {
    harness.vm.set_clock_scope(None);
}

/// Runs `seconds` of game time in steps of a quarter second; the traces of all of them.
fn run_seconds(harness: &mut Harness, seconds: f32) -> Vec<String> {
    let mut all = Vec::new();
    let steps = (seconds / 0.25).round() as u32;
    for _ in 0..steps {
        all.extend(traces(&harness.run_for(0.25, 100_000)));
    }
    all
}

fn sleeper(name: &str, seconds: f32) -> ObjectBuilder {
    script(name)
        .parent("ObjectReference")
        .function(wait(func("OnInit"), seconds).trace(string(name)))
}

fn other_property(name: &str) -> Vec<PropertyInput> {
    parse_properties(&format!(
        r#"[{{"name": "{name}", "type": "object", "value": {{"form_key": "{OTHER}", "alias": -1}}}}]"#
    ))
    .unwrap()
}

fn start_property() -> Vec<PropertyInput> {
    parse_properties(&format!(
        r#"[{{"name": "Source", "type": "object", "value": {{"form_key": "{START}", "alias": -1}}}}]"#
    ))
    .unwrap()
}

fn with_object_property(builder: ObjectBuilder, name: &str, ty: &str) -> ObjectBuilder {
    let variable = format!("::{name}_var");
    builder
        .variable(&variable, ty, none())
        .auto_property(name, ty, &variable)
}

fn call_no_wait(f: FunctionBuilder, target: &str, function: &str) -> FunctionBuilder {
    f.method(
        "CallFunctionNoWait",
        id(target),
        "::nonevar",
        vec![string(function), none()],
    )
}

fn start_timer(f: FunctionBuilder, seconds: f32) -> FunctionBuilder {
    f.method(
        "StartTimer",
        id("self"),
        "::nonevar",
        vec![float(seconds), int(1)],
    )
}

#[test]
fn a_sleeper_of_the_scope_wakes_and_one_outside_stands_still_until_the_scope_is_lifted() {
    let mut harness = harness([sleeper("Inside", 1.0), sleeper("Outside", 1.0)]);
    harness.attach(START, "Inside");
    harness.attach(OTHER, "Outside");
    scope_to(&mut harness, &[START]);

    let scoped = run_seconds(&mut harness, 3.0);
    lift_scope(&mut harness);
    let lifted = run_seconds(&mut harness, 1.0);

    assert_eq!(scoped, ["Inside"]);
    assert_eq!(lifted, ["Outside"]);
}

#[test]
fn a_zero_wait_outside_the_scope_does_not_wake_on_a_zero_step_and_one_inside_does() {
    let mut harness = harness([sleeper("Inside", 0.0), sleeper("Outside", 0.0)]);
    harness.attach(START, "Inside");
    harness.attach(OTHER, "Outside");
    scope_to(&mut harness, &[START]);

    let scoped: Vec<String> = (0..4).flat_map(|_| traces(&harness.run())).collect();
    lift_scope(&mut harness);
    let lifted = traces(&harness.run());

    assert_eq!(scoped, ["Inside"]);
    assert_eq!(lifted, ["Outside"]);
}

#[test]
fn no_timer_advances_or_expires_while_the_scope_is_set_and_they_count_from_its_lifting() {
    let timed = |name: &str, seconds: f32| {
        script(name)
            .parent("ObjectReference")
            .function(start_timer(func("OnInit"), seconds))
            .function(
                func("OnTimer")
                    .param("aiTimerID", "Int")
                    .trace(string(name)),
            )
    };
    let mut harness = harness([timed("ZeroInside", 0.0), timed("TwoOutside", 2.0)]);
    harness.attach(START, "ZeroInside");
    harness.attach(OTHER, "TwoOutside");
    scope_to(&mut harness, &[START]);

    let scoped = run_seconds(&mut harness, 10.0);
    lift_scope(&mut harness);
    let at_once = traces(&harness.run());
    let before_two = run_seconds(&mut harness, 1.75);
    let at_two = run_seconds(&mut harness, 0.25);

    assert_eq!(scoped, Vec::<String>::new());
    assert_eq!(at_once, ["ZeroInside"]);
    assert_eq!(before_two, Vec::<String>::new());
    assert_eq!(at_two, ["TwoOutside"]);
}

#[test]
fn a_stack_the_scope_starts_without_waiting_and_its_own_children_keep_the_clock() {
    let starter = with_object_property(
        script("Starter").parent("ObjectReference"),
        "Other",
        "Helper",
    )
    .function(call_no_wait(func("OnInit"), "::Other_var", "Child"));
    let helper = script("Helper")
        .parent("ObjectReference")
        .function(call_no_wait(
            wait(func("Child"), 1.0).trace(string("child")),
            "self",
            "Grandchild",
        ))
        .function(wait(func("Grandchild"), 1.0).trace(string("grandchild")));
    let mut harness = harness([starter, helper]);
    harness.attach(OTHER, "Helper");
    harness.attach_with(START, "Starter", &other_property("Other"));
    scope_to(&mut harness, &[START]);

    let scoped = run_seconds(&mut harness, 2.5);

    assert_eq!(scoped, ["child", "grandchild"]);
}

/// The listener's `OnInit` calls into the scope, which sends the event while the listener's
/// `OnInit` still runs: the event waits behind it and its handler keeps the mark.
#[test]
fn an_event_the_scope_sends_keeps_the_mark_while_it_waits_behind_an_oninit() {
    let sender = script("Sender").parent("ObjectReference").function(
        func("Fire")
            .local("args", "Var[]")
            .op(Opcode::ArrayCreate, [id("args"), int(0)])
            .method(
                "SendCustomEvent",
                id("self"),
                "::nonevar",
                vec![string(EVENT), id("args")],
            ),
    );
    let on_init = func("OnInit")
        .method(
            "RegisterForCustomEvent",
            id("self"),
            "::nonevar",
            vec![id("::Source_var"), string(EVENT)],
        )
        .method("Fire", id("::Source_var"), "::nonevar", vec![]);
    let on_ping = wait(
        func(&format!("::remote_{EVENT}"))
            .param("akSender", "Sender")
            .param("akArgs", "Var[]"),
        1.0,
    )
    .trace(string("heard"));
    let listener = with_object_property(
        script("Listener").parent("ObjectReference"),
        "Source",
        "Sender",
    )
    .function(on_init)
    .function(on_ping);
    let mut harness = harness([sender, listener]);
    harness.attach(START, "Sender");
    harness.attach_with(OTHER, "Listener", &start_property());
    scope_to(&mut harness, &[START]);

    let scoped = run_seconds(&mut harness, 1.5);

    assert_eq!(scoped, ["heard"]);
    assert_eq!(harness.vm.stats().errors, 0);
}

/// A script whose handler or function `entry` waits a second, then traces the script's name.
fn waiting_on(entry: &str, name: &str) -> ObjectBuilder {
    script(name)
        .parent("ObjectReference")
        .function(wait(func(entry), 1.0).trace(string(name)))
}

#[test]
fn an_engine_event_outside_the_scope_is_not_marked_and_a_game_start_one_is() {
    use crate::papyrus::Origin;
    let mut harness = harness([
        waiting_on("OnPing", "ByEngine"),
        waiting_on("OnPing", "ByStart"),
    ]);
    harness.attach("engine", "ByEngine");
    harness.attach("script", "ByStart");
    harness.run();
    scope_to(&mut harness, &[]);

    harness
        .vm
        .post_event("OnPing", &identity("engine"), &[], Origin::Engine);
    harness
        .vm
        .post_event("OnPing", &identity("script"), &[], Origin::GameStart);
    let scoped = run_seconds(&mut harness, 2.0);

    assert_eq!(scoped, ["ByStart"]);
}

#[test]
fn a_function_called_by_the_engine_outside_the_scope_is_not_marked_and_a_game_start_one_is() {
    use crate::papyrus::Origin;
    let mut harness = harness([
        waiting_on("Ping", "ByEngine"),
        waiting_on("Ping", "ByStart"),
    ]);
    harness.attach("engine", "ByEngine");
    harness.attach("script", "ByStart");
    harness.run();
    scope_to(&mut harness, &[]);

    harness
        .vm
        .call_function(&identity("engine"), "ByEngine", "Ping", &[], Origin::Engine)
        .expect("the engine's call starts");
    harness
        .vm
        .call_function(
            &identity("script"),
            "ByStart",
            "Ping",
            &[],
            Origin::GameStart,
        )
        .expect("the game start's call starts");
    let scoped = run_seconds(&mut harness, 2.0);

    assert_eq!(scoped, ["ByStart"]);
}
