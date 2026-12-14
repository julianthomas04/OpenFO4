//! Adversarial tests of the virtual machine. Tests ignored with `attack: <id>` demonstrate an
//! open defect and fail until it is fixed; the others pin behaviour the attack confirmed.

use crate::papyrus::effects::ScriptEffect;
use crate::papyrus::library::LoadError;
use crate::papyrus::opcode::Opcode;
use crate::papyrus::properties::{PropertyValue, parse_properties};
use crate::papyrus::test_pex::{ObjectBuilder, float, func, id, int, none, script, string};
use crate::papyrus::test_vm::{
    FunctionExt, Harness, REF, Scripts, host_form, identity, run_script, traces,
};
use crate::papyrus::value::Value;

fn harness(builders: impl IntoIterator<Item = ObjectBuilder>) -> Harness {
    let mut scripts = Scripts::with_base_types();
    for builder in builders {
        scripts = scripts.add(builder);
    }
    Harness::new(scripts)
}

/// The FO4 compiler reads an inherited auto property through the parent's backing variable
/// (`::Name_var`) instead of `propget`; 1,109 instructions of the game's scripts do so.
#[test]
#[ignore = "attack: F1 inherited auto property variables do not link"]
fn a_child_reads_the_backing_variable_of_an_inherited_auto_property() {
    let parent = script("Parent")
        .parent("ObjectReference")
        .variable("::Count_var", "Int", int(7))
        .auto_property("Count", "Int", "::Count_var");
    let child = script("Child")
        .parent("Parent")
        .variable("result", "Int", none())
        .function(func("OnInit").op(Opcode::Assign, [id("result"), id("::Count_var")]));
    let mut harness = harness([parent, child]);
    harness.attach(REF, "Child");

    harness.run();

    assert_eq!(harness.variable(REF, "Child", "result"), Value::Int(7));
    assert_eq!(harness.vm.stats().errors, 0);
}

/// The game's `ScriptObject.pex` implements `GotoState` and `GetState` in script over the
/// implicit `::State` variable (mnemonic of its code: `soldState = ::State`, `self.OnEndState(new)`,
/// `::State = new`, `self.OnBeginState(soldState)`; `return ::State`). The machine links `::State`
/// as an unresolved identifier, so every real `GotoState` ends its stack (413 stacks in the
/// real-data event run).
fn script_object_as_the_game_declares_it() -> ObjectBuilder {
    script("ScriptObject")
        .function(
            func("GotoState")
                .param("asNewState", "String")
                .local("soldState", "String")
                .op(Opcode::Assign, [id("soldState"), id("::State")])
                .method(
                    "OnEndState",
                    id("self"),
                    "::nonevar",
                    vec![id("asNewState")],
                )
                .op(Opcode::Assign, [id("::State"), id("asNewState")])
                .method(
                    "OnBeginState",
                    id("self"),
                    "::nonevar",
                    vec![id("soldState")],
                ),
        )
        .function(func("GetState").returns("String").ret(id("::State")))
        .function(func("OnBeginState").param("asOldState", "String"))
        .function(func("OnEndState").param("asNewState", "String"))
        .function(func("OnInit"))
}

#[test]
#[ignore = "attack: F0 the implicit ::State variable of the real ScriptObject does not link"]
fn goto_state_of_the_real_script_object_switches_state_and_runs_the_state_events() {
    let mut scripts = Scripts::default().add(script_object_as_the_game_declares_it());
    scripts = scripts.add(script("Form").parent("ScriptObject"));
    scripts = scripts.add(script("ObjectReference").parent("Form"));
    scripts = scripts.add(
        script("Debug").function(
            func("Trace")
                .native()
                .global()
                .param("asTextToPrint", "String")
                .param("aiSeverity", "Int"),
        ),
    );
    let builder = script("T")
        .parent("ObjectReference")
        .variable("result", "String", none())
        .function(
            func("OnInit")
                .method("GotoState", id("self"), "::nonevar", vec![string("Busy")])
                .method("GetState", id("self"), "result", vec![]),
        )
        .state(
            "Busy",
            [func("OnBeginState")
                .param("asOldState", "String")
                .trace(string("entered"))],
        );
    let mut harness = Harness::new(scripts.add(builder));
    harness.attach(REF, "T");

    let traces = traces(&harness.run());

    assert_eq!(traces, ["entered"]);
    assert_eq!(harness.variable(REF, "T", "result"), Value::string("Busy"));
    assert_eq!(harness.vm.stats().errors, 0);
}

/// `ObjectReference.pex` declares the full properties `X`, `Y`, `Z`; `FollowersScript` reads
/// `playerRef.X`. A form value without an attached script never reaches native-type properties.
#[test]
#[ignore = "attack: F7 properties of native types are unreachable on plain form values"]
fn a_property_of_a_native_type_is_read_on_a_form_without_scripts() {
    let reference = script("ObjectReference").parent("Form").accessor_property(
        "X",
        "Float",
        Some(func("X").returns("Float").ret(float(5.0))),
        None,
    );
    let builder = script("T")
        .parent("ObjectReference")
        .variable("result", "Float", none())
        .function(
            func("OnInit")
                .local("player", "Actor")
                .global_call("Game", "GetPlayer", "player", vec![])
                .op(Opcode::PropGet, [id("X"), id("player"), id("result")]),
        );
    let mut harness = Harness::new(Scripts::with_base_types().add(reference).add(builder));
    harness.host.player = Some(host_form("player", "Actor"));
    harness.attach(REF, "T");

    harness.run();

    assert_eq!(harness.variable(REF, "T", "result"), Value::Float(5.0));
}

/// The shape the installer writes into `script_attachments.properties` (synthetic values).
const INSTALLER_SHAPED_PROPERTIES: &str = r#"[
    {"name": "Door", "flags": 1, "type": "object", "value": {"form_key": "000ABC:Some.esm", "alias": -1}},
    {"name": "Doors", "flags": 1, "type": "object_array", "value": [{"form_key": "000ABD:Some.esm", "alias": -1}]},
    {"name": "Counts", "flags": 1, "type": "int_array", "value": [1, 2]},
    {"name": "Pairs", "flags": 1, "type": "struct_array", "value": [[{"name": "a", "flags": 1, "type": "int", "value": 1}]]}
]"#;

#[test]
#[ignore = "attack: F2 the property parser does not read the installer's JSON shape"]
fn the_property_parser_reads_the_shape_the_installer_writes() {
    let parsed =
        parse_properties(INSTALLER_SHAPED_PROPERTIES).unwrap_or_else(|error| panic!("{error}"));

    assert_eq!(
        parsed[0].value,
        PropertyValue::Object {
            form: "000ABC:Some.esm".into(),
            alias: None
        }
    );
    assert_eq!(
        parsed[2].value,
        PropertyValue::Array(vec![PropertyValue::Int(1), PropertyValue::Int(2)])
    );
    assert_eq!(parsed.len(), 4);
}

/// `Door.Disable()` and `Door as ObjectReference` on a property naming a form the host has not
/// registered before the attach.
#[test]
#[ignore = "attack: F3 property objects of unregistered forms have no native type"]
fn a_property_object_answers_native_calls_and_casts_of_its_declared_type() {
    let builder = script("T")
        .parent("ObjectReference")
        .variable("::Door_var", "ObjectReference", none())
        .variable("cast", "ObjectReference", none())
        .auto_property("Door", "ObjectReference", "::Door_var")
        .function(
            func("OnInit")
                .local("::form", "Form")
                .op(Opcode::Cast, [id("::form"), id("::Door_var")])
                .op(Opcode::Cast, [id("cast"), id("::form")])
                .method("Disable", id("::Door_var"), "::nonevar", vec![none()]),
        );
    let properties =
        parse_properties(r#"[{"name": "Door", "type": "object", "value": {"form": "door"}}]"#)
            .unwrap();
    let mut harness = harness([builder]);
    harness.attach_with(REF, "T", &properties);

    let effects = harness.run();

    assert_eq!(
        effects,
        [ScriptEffect::SetEnabled {
            target: identity("door"),
            enabled: false
        }]
    );
    assert_ne!(harness.variable(REF, "T", "cast"), Value::None);
}

/// A function that calls itself forever keeps a frame per call; the stack must end with an
/// error at a depth limit instead of growing for as long as the game runs.
#[test]
#[ignore = "attack: F4 recursion depth is unbounded"]
fn unbounded_recursion_ends_the_stack_with_an_error() {
    let builder = script("T")
        .function(func("Recurse").method("Recurse", id("self"), "::nonevar", vec![]))
        .function(func("OnInit").method("Recurse", id("self"), "::nonevar", vec![]));
    let mut harness = harness([builder]);
    harness.attach(REF, "T");

    for _ in 0..10 {
        harness.run_for(0.0, 100_000);
    }

    assert_eq!(harness.vm.stats().stacks_alive, 0);
    assert!(harness.vm.stats().errors >= 1);
}

/// `Var[]` arrays can hold themselves; their string conversion is cut at depth 8 but not in
/// width, so six self-references print 6^8 nested arrays inside one instruction, and 128 would
/// hang the frame without the budget ever being consulted.
#[test]
#[ignore = "attack: F5 string conversion of a self-containing array grows exponentially"]
fn printing_a_self_containing_array_stays_small() {
    let mut body = func("OnInit")
        .local("arr", "Var[]")
        .local("::var", "Var")
        .op(Opcode::ArrayCreate, [id("arr"), int(6)])
        .op(Opcode::Cast, [id("::var"), id("arr")]);
    for index in 0..6 {
        body = body.op(
            Opcode::ArraySetElement,
            [id("arr"), int(index), id("::var")],
        );
    }
    let (_, traces) = run_script(script("T").function(body.trace(id("arr"))), "T");

    assert!(traces[0].len() < 100_000, "{} bytes", traces[0].len());
}

/// "Threading Notes (Papyrus)": a latent call frees the instance, so further events run while
/// the first waits; ten thousand of them run in arrival order within one run.
#[test]
fn an_event_storm_on_a_waiting_instance_runs_every_event_in_arrival_order() {
    let builder = script("T")
        .function(func("OnActivate").trace(string("first")).global_call(
            "Utility",
            "Wait",
            "::nonevar",
            vec![float(1.0)],
        ))
        .function(func("OnHit").param("n", "Int").trace(id("n")));
    let mut harness = harness([builder]);
    harness.attach(REF, "T");
    harness.run();
    harness.post("OnActivate", REF, &[]);
    for n in 0..10_000 {
        harness.post("OnHit", REF, &[Value::Int(n)]);
    }

    let traces = traces(&harness.run_for(0.0, 1_000_000));

    let expected: Vec<String> = std::iter::once("first".to_owned())
        .chain((0..10_000).map(|n| n.to_string()))
        .collect();
    assert_eq!(traces, expected);
    assert_eq!(harness.vm.stats().stacks_alive, 1);
}

/// A stack queued for the lock of an instance that is detached ends; a script attached to the
/// same form afterwards starts afresh with its own `OnInit`.
#[test]
fn reattaching_after_a_detach_with_queued_stacks_starts_a_fresh_instance() {
    let builder = script("T")
        .variable("count", "Int", none())
        .function(func("OnInit").trace(string("init")))
        .function(
            func("OnActivate")
                .op(Opcode::IAdd, [id("count"), id("count"), int(1)])
                .op(Opcode::IAdd, [id("count"), id("count"), int(1)])
                .trace(id("count")),
        );
    let mut harness = harness([builder]);
    harness.attach(REF, "T");
    harness.run();
    harness.post("OnActivate", REF, &[]);
    harness.post("OnActivate", REF, &[]);
    harness.run_for(0.0, 1);

    harness.vm.detach(&identity(REF));
    harness.attach(REF, "T");
    harness.post("OnActivate", REF, &[]);

    assert_eq!(traces(&harness.run()), ["init", "2"]);
    let stats = harness.vm.stats();
    assert_eq!(
        (stats.stacks_alive, stats.instances, stats.errors),
        (0, 1, 0)
    );
}

/// Hostile but well-formed scripts: each must be refused at attach or end its own stack, never
/// panic or hang.
#[test]
fn hostile_scripts_are_refused_or_end_their_own_stack() {
    let many_args: Vec<_> = (0..u16::MAX).map(|_| int(1)).collect();
    let cases: Vec<(&str, ObjectBuilder)> = vec![
        (
            "jump past the end",
            script("H").function(func("OnInit").op(Opcode::Jmp, [int(2)])),
        ),
        (
            "jump before the start",
            script("H").function(func("OnInit").op(Opcode::JmpT, [boolean_true(), int(-5)])),
        ),
        (
            "missing local",
            script("H").function(func("OnInit").op(Opcode::Assign, [id("ghost"), int(1)])),
        ),
        (
            "constant as destination",
            script("H").function(func("OnInit").op(Opcode::Assign, [int(1), int(1)])),
        ),
        (
            "float jump offset",
            script("H").function(func("OnInit").op(Opcode::Jmp, [float(1.0)])),
        ),
        (
            "65535 arguments",
            script("H")
                .function(func("F"))
                .function(func("OnInit").method("F", id("self"), "::nonevar", many_args)),
        ),
        ("no instructions", script("H").function(func("OnInit"))),
        (
            "names differing in case",
            script("H")
                .variable("x", "Int", int(1))
                .variable("X", "Float", float(2.0))
                .function(func("OnInit").local("x", "String").trace(id("X"))),
        ),
        ("extends itself", script("H").parent("H")),
        (
            "struct member of an unknown type",
            script("H")
                .struct_def("S", &[("m", "NoSuchType", none())])
                .function(
                    func("OnInit")
                        .local("s", "H#S")
                        .op(Opcode::StructCreate, [id("s")])
                        .trace(id("s")),
                ),
        ),
        (
            "array create of a non-array",
            script("H").function(
                func("OnInit")
                    .local("n", "Int")
                    .op(Opcode::ArrayCreate, [id("n"), int(3)]),
            ),
        ),
    ];
    for (case, builder) in cases {
        let mut harness = harness([builder]);
        let attached = harness
            .vm
            .attach(&host_form(REF, "ObjectReference"), "H", &[]);
        match attached {
            Ok(()) => {
                harness.run();
            }
            Err(error) => assert!(
                matches!(
                    error.cause,
                    LoadError::Link(_) | LoadError::Parent { .. } | LoadError::Cycle
                ),
                "{case}: {error}"
            ),
        }
        assert_eq!(harness.vm.stats().stacks_alive, 0, "{case}");
    }
}

fn boolean_true() -> crate::papyrus::pex::Value {
    crate::papyrus::test_pex::boolean(true)
}

#[test]
fn a_parent_cycle_is_refused_at_attach() {
    let mut harness = harness([script("A").parent("B"), script("B").parent("A")]);
    let error = harness
        .vm
        .attach(&host_form(REF, "ObjectReference"), "A", &[])
        .unwrap_err();
    assert!(matches!(error.cause, LoadError::Parent { .. }), "{error}");
}

proptest::proptest! {
    #[test]
    fn the_property_parser_never_panics(json in r#"[\[\]{}",:a-z0-9 \-.]{0,64}"#) {
        let _ = parse_properties(&json);
    }

    #[test]
    fn the_property_parser_never_panics_on_typed_entries(
        ty in "(object|string|int|float|bool|var|struct)(\\[\\])?",
        value in r#"(null|1|-1|1.5|true|"x"|\[\]|\[1\]|\{\}|\{"form":"k"\}|\{"type":"int","value":1\})"#,
    ) {
        let json = format!(r#"[{{"name":"P","type":"{ty}","value":{value}}}]"#);
        let _ = parse_properties(&json);
    }
}
