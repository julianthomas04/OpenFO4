//! `natives` of `OPENFO4_DIAG`: the arguments of the watched native calls.

use std::rc::Rc;

use crate::audio::test_support::SharedBuffer;
use crate::diag::test_support::{ConfigGuard, infos, watching, with_config};
use crate::diag::{DiagnosticsConfig, NativeName};
use crate::papyrus::class::StructType;
use crate::papyrus::native_arg_trace::format_value;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{ObjectBuilder, boolean, func, id, int, none, script, string};
use crate::papyrus::test_vm::{FunctionExt, Harness, Scripts, host_form};
use crate::papyrus::types::{StructName, TypeRef};
use crate::papyrus::value::{ArrayRef, StructRef, Value};
use crate::papyrus::{Name, ScriptEffect};

const ITEM: &str = "0000AB:Test.esm";

/// `Bag`, whose native `Put` and `Take` nothing binds.
fn bag() -> ObjectBuilder {
    script("Bag")
        .parent("ObjectReference")
        .function(
            func("Put")
                .native()
                .param("akItem", "Form")
                .param("count", "Int")
                .param("silent", "Bool"),
        )
        .function(func("Take").native())
}

/// `Caller`, a `Bag` that puts its `Item` in itself once per count in `counts` on init.
fn caller(counts: &[i32]) -> ObjectBuilder {
    let on_init = counts.iter().fold(func("OnInit"), |function, count| {
        function.method(
            "Put",
            id("self"),
            "::nonevar",
            vec![id("::Item_var"), int(*count), boolean(true)],
        )
    });
    script("Caller")
        .parent("Bag")
        .variable("::Item_var", "Form", none())
        .auto_property("Item", "Form", "::Item_var")
        .function(on_init)
}

fn notifier() -> ObjectBuilder {
    script("Notifier")
        .parent("ObjectReference")
        .function(func("OnInit").global_call(
            "Debug",
            "Notification",
            "::nonevar",
            vec![string("probe")],
        ))
}

fn item_property() -> Vec<crate::papyrus::properties::PropertyInput> {
    parse_properties(&format!(
        r#"[{{"name": "Item", "type": "object", "value": {{"form_key": "{ITEM}", "alias": -1}}}}]"#
    ))
    .unwrap()
}

/// Runs `Caller` with `scripts` on the form `ref` and returns what the diagnostics logged.
fn run_caller(harness: &mut Harness) -> Vec<String> {
    harness
        .vm
        .register_form(&host_form(ITEM, "ObjectReference"));
    infos(|| {
        harness.attach_with("ref", "Caller", &item_property());
        harness.run();
    })
}

fn caller_harness(counts: &[i32]) -> Harness {
    Harness::new(Scripts::with_base_types().add(bag()).add(caller(counts)))
}

fn watch(harness: &mut Harness, names: &[&str]) -> ConfigGuard {
    harness.vm.machine_mut().arg_trace =
        crate::papyrus::native_arg_trace::NativeArgTrace::from_config(&watching(names));
    with_config(watching(names))
}

#[test]
fn a_watched_unbound_native_logs_one_line_with_form_ids_and_values() {
    let mut harness = caller_harness(&[3]);
    let _guard = watch(&mut harness, &["Bag.Put"]);

    assert_eq!(
        run_caller(&mut harness),
        [
            "native: Bag.Put bound=false caller=Caller.OnInit on=ref self=ref args=[0000AB:Test.esm, 3, true]"
        ]
    );
}

#[test]
fn a_watched_bound_native_logs_a_string_length_only_and_still_runs() {
    let mut harness = Harness::new(Scripts::with_base_types().add(notifier()));
    let _guard = watch(&mut harness, &["Debug.Notification"]);

    let mut effects = Vec::new();
    let logged = infos(|| {
        harness.attach("ref", "Notifier");
        effects = harness.run();
    });

    assert_eq!(
        logged,
        [
            "native: Debug.Notification bound=true caller=Notifier.OnInit on=ref self=- args=[str(len=5)]"
        ]
    );
    assert!(effects.contains(&ScriptEffect::Notify("probe".to_owned())));
}

#[test]
fn an_unwatched_native_logs_nothing() {
    let mut harness = caller_harness(&[3]);
    let _guard = watch(&mut harness, &["Bag.Take"]);

    assert_eq!(run_caller(&mut harness), Vec::<String>::new());
}

#[test]
fn every_call_logs_once_in_call_order() {
    let mut harness = caller_harness(&[3, 5]);
    let _guard = watch(&mut harness, &["Bag.Put"]);

    let logged = run_caller(&mut harness);

    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(
        logged[0].ends_with("args=[0000AB:Test.esm, 3, true]"),
        "{logged:?}"
    );
    assert!(
        logged[1].ends_with("args=[0000AB:Test.esm, 5, true]"),
        "{logged:?}"
    );
}

#[test]
fn without_a_watch_set_nothing_is_logged() {
    let _guard = with_config(watching(&["Bag.Put"]));
    let mut harness = caller_harness(&[3]);
    harness.vm.machine_mut().arg_trace = None;

    assert_eq!(run_caller(&mut harness), Vec::<String>::new());
}

#[test]
fn the_two_switches_are_independent() {
    let mut harness = caller_harness(&[3]);
    harness.vm.machine_mut().trace_calls = true;
    let _guard = watch(&mut harness, &["Bag.Put"]);
    harness
        .vm
        .register_form(&host_form(ITEM, "ObjectReference"));
    let log = SharedBuffer::default();

    let guard = log.capture("openfo4::papyrus=trace,openfo4::diag=trace");
    harness.attach_with("ref", "Caller", &item_property());
    harness.run();
    drop(guard);
    let text = log.drain();

    assert_eq!(text.matches("UNBOUND native Bag.Put").count(), 1, "{text}");
    assert_eq!(
        text.matches("native: Bag.Put bound=false").count(),
        1,
        "{text}"
    );
}

#[test]
fn trace_calls_without_a_watch_set_adds_no_argument_line() {
    let _guard = with_config(watching(&["Bag.Put"]));
    let mut harness = caller_harness(&[3]);
    harness.vm.machine_mut().trace_calls = true;
    harness.vm.machine_mut().arg_trace = None;
    harness
        .vm
        .register_form(&host_form(ITEM, "ObjectReference"));
    let log = SharedBuffer::default();

    let guard = log.capture("openfo4::papyrus=trace,openfo4::diag=trace");
    harness.attach_with("ref", "Caller", &item_property());
    harness.run();
    drop(guard);

    assert!(!log.drain().contains("native: Bag.Put"));
}

#[test]
fn a_machine_built_under_a_config_watches_the_configured_natives() {
    let _guard = with_config(watching(&["Bag.Put"]));
    let mut harness = caller_harness(&[3]);

    assert_eq!(run_caller(&mut harness).len(), 1);
}

#[test]
fn a_machine_built_under_an_empty_config_logs_nothing() {
    let _guard = with_config(DiagnosticsConfig::default());
    let mut harness = caller_harness(&[3]);
    let _guard = with_config(watching(&["Bag.Put"]));

    assert_eq!(run_caller(&mut harness), Vec::<String>::new());
}

#[test]
fn format_value_prints_each_kind() {
    let key = |_| String::from("unused");
    let pair = Rc::new(StructType {
        name: StructName {
            script: Name::new("Probe"),
            name: Name::new("Pair"),
        },
        members: Vec::new(),
    });
    let twenty = ArrayRef::new(TypeRef::Int, (0..20).map(Value::Int).collect());
    let nested = ArrayRef::new(
        TypeRef::Var,
        vec![
            Value::Int(1),
            Value::Array(ArrayRef::new(TypeRef::Int, vec![Value::Int(2)])),
        ],
    );

    for (value, text) in [
        (Value::None, "None"),
        (Value::Int(-7), "-7"),
        (Value::Float(1.5), "1.5"),
        (Value::Bool(true), "true"),
        (Value::string("abc"), "str(len=3)"),
        (Value::string("héllo"), "str(len=6)"),
        (Value::Struct(StructRef::new(pair)), "struct Probe#Pair"),
        (Value::Array(nested), "[1, [2]]"),
    ] {
        assert_eq!(format_value(&value, &key), text);
    }
    assert_eq!(
        format_value(&Value::Array(twenty), &key),
        "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, ...+4]"
    );
}

#[test]
fn the_watch_is_case_insensitive_on_the_declaring_script() {
    let mut harness = caller_harness(&[3]);
    let _guard = watch(&mut harness, &["bag.put"]);

    let logged = run_caller(&mut harness);

    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].starts_with("native: Bag.Put bound=false"),
        "{logged:?}"
    );
    assert_eq!(NativeName::new("bag", "put"), NativeName::new("Bag", "Put"));
}
