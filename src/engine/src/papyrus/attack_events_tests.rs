//! Adversarial tests of custom and remote events. Tests ignored with `attack: <id>` demonstrate
//! an open defect and fail until it is fixed.

use crate::papyrus::properties::{PropertyInput, parse_properties};
use crate::papyrus::test_pex::{FunctionBuilder, ObjectBuilder, func, id, none, script, string};
use crate::papyrus::test_vm::{FunctionExt, Harness, harness, host_form, traces};

const DOOR: &str = "door";

/// `Watcher`, whose property `Target` holds the door and whose `OnInit` registers for the door's
/// `OnActivate`.
fn watcher(functions: impl IntoIterator<Item = FunctionBuilder>) -> ObjectBuilder {
    let on_init = func("OnInit").local("ok", "Bool").method(
        "RegisterForRemoteEvent",
        id("self"),
        "ok",
        vec![id("::Target_var"), string("OnActivate")],
    );
    let builder = script("Watcher")
        .parent("ObjectReference")
        .variable("::Target_var", "ObjectReference", none())
        .auto_property("Target", "ObjectReference", "::Target_var")
        .function(on_init);
    functions.into_iter().fold(builder, ObjectBuilder::function)
}

fn handler(ty: &str, param: &str) -> FunctionBuilder {
    func(&format!("::remote_{ty}_OnActivate"))
        .param("akSender", param)
        .param("akActionRef", "ObjectReference")
        .trace(string(ty))
        .trace(id("akSender"))
}

fn target() -> Vec<PropertyInput> {
    parse_properties(&format!(
        r#"[{{"name": "Target", "type": "object", "value": {{"form_key": "{DOOR}", "alias": -1}}}}]"#
    ))
    .unwrap()
}

fn activate(harness: &mut Harness) -> Vec<String> {
    let player = harness.vm.form_value(&host_form("player", "Actor"));
    harness.post("OnActivate", DOOR, &[player]);
    traces(&harness.run())
}
/// A sender with two scripts: the handler of the script is more derived than the one of the
/// native type both scripts extend.
#[test]
#[ignore = "attack: most-derived-two-scripts"]
fn the_most_derived_handler_wins_for_a_sender_with_two_scripts() {
    let first = script("First").parent("ObjectReference");
    let second = script("Second").parent("ObjectReference");
    let mut harness = harness([
        first,
        second,
        watcher([
            handler("ObjectReference", "ObjectReference"),
            handler("Second", "Second"),
        ]),
    ]);
    harness.attach(DOOR, "First");
    harness.attach(DOOR, "Second");
    harness.attach_with("w", "Watcher", &target());
    harness.run();

    assert_eq!(activate(&mut harness)[0], "Second");
}
/// A sender of the native type `Actor` that carries a script extending `ObjectReference`:
/// `Actor` is more derived than `ObjectReference`.
#[test]
#[ignore = "attack: most-derived-known-type"]
fn the_native_type_of_the_sender_counts_as_more_derived_than_a_base_of_its_script() {
    let door = script("Door").parent("ObjectReference");
    let mut harness = harness([
        door,
        watcher([
            handler("ObjectReference", "ObjectReference"),
            handler("Actor", "Actor"),
        ]),
    ]);
    harness.vm.register_form(&host_form(DOOR, "Actor"));
    harness.attach(DOOR, "Door");
    harness.attach_with("w", "Watcher", &target());
    harness.run();

    assert_eq!(activate(&mut harness)[0], "Actor");
}

fn ping_sender() -> ObjectBuilder {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::test_pex::int;
    script("Sender").parent("ObjectReference").function(
        func("OnActivate")
            .local("args", "Var[]")
            .op(Opcode::ArrayCreate, [id("args"), int(0)])
            .method(
                "SendCustomEvent",
                id("self"),
                "::nonevar",
                vec![string("sender_Ping"), id("args")],
            ),
    )
}

fn ping_listener() -> ObjectBuilder {
    script("Listener")
        .parent("ObjectReference")
        .variable("::Source_var", "Sender", none())
        .auto_property("Source", "Sender", "::Source_var")
        .function(func("OnInit").method(
            "RegisterForCustomEvent",
            id("self"),
            "::nonevar",
            vec![id("::Source_var"), string("sender_Ping")],
        ))
        .function(
            func("::remote_sender_Ping")
                .param("akSender", "Sender")
                .param("akArgs", "Var[]")
                .trace(string("heard")),
        )
}

/// The registration is of the sender object; a script attached to the form later is another
/// object.
#[test]
#[ignore = "attack: stale-custom-registration"]
fn a_custom_registration_does_not_outlive_the_sender_it_was_made_for() {
    let mut harness = harness([ping_sender(), ping_listener()]);
    harness.attach("sender", "Sender");
    let source = parse_properties(
        r#"[{"name": "Source", "type": "object", "value": {"form_key": "sender", "alias": -1}}]"#,
    )
    .unwrap();
    harness.attach_with("l", "Listener", &source);
    harness.run();
    harness
        .vm
        .detach(&crate::papyrus::test_vm::identity("sender"));
    harness.attach("sender", "Sender");
    harness.run();

    harness.post("OnActivate", "sender", &[]);

    assert_eq!(traces(&harness.run()), Vec::<String>::new());
}

/// `CallFunction("Fragment", ["abc"])` for an `Int` parameter.
#[test]
#[ignore = "attack: callfunction-wrong-type"]
fn call_function_with_an_argument_of_the_wrong_type_is_logged() {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::test_pex::int;
    let caller = script("T").parent("ObjectReference").function(
        func("OnActivate")
            .local("args", "Var[]")
            .op(Opcode::ArrayCreate, [id("args"), int(1)])
            .op(Opcode::ArraySetElement, [id("args"), int(0), string("abc")])
            .method(
                "CallFunction",
                id("self"),
                "::nonevar",
                vec![string("Fragment"), id("args")],
            ),
    );
    let caller = caller.function(func("Fragment").param("n", "Int").trace(id("n")));
    let mut harness = harness([caller]);
    harness.attach("t", "T");
    harness.run();
    harness.post("OnActivate", "t", &[]);
    harness.run();

    assert_eq!(harness.vm.stats().errors, 1);
}
