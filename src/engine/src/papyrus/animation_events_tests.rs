//! Animation events: `RegisterForAnimationEvent` and the `OnAnimationEvent` the engine posts when a
//! clip passes a marker.

use crate::papyrus::properties::{PropertyInput, parse_properties};
use crate::papyrus::test_pex::{FunctionBuilder, ObjectBuilder, func, id, none, script, string};
use crate::papyrus::test_vm::{FunctionExt, Harness, harness, host_form, identity, traces};

const DOOR: &str = "door";
const OTHER: &str = "other";

/// `Watcher`, whose property `Target` holds the door and whose `OnInit` registers for the door's
/// animation event `registered`; `OnAnimationEvent` traces the sender and the event name.
fn watcher(
    registered: &str,
    functions: impl IntoIterator<Item = FunctionBuilder>,
) -> ObjectBuilder {
    let on_init = func("OnInit")
        .local("ok", "Bool")
        .method(
            "RegisterForAnimationEvent",
            id("self"),
            "ok",
            vec![id("::Target_var"), string(registered)],
        )
        .trace(id("ok"));
    let builder = script("Watcher")
        .parent("ObjectReference")
        .variable("::Target_var", "ObjectReference", none())
        .auto_property("Target", "ObjectReference", "::Target_var")
        .function(on_init)
        .function(heard());
    functions.into_iter().fold(builder, ObjectBuilder::function)
}

fn heard() -> FunctionBuilder {
    func("OnAnimationEvent")
        .param("akSource", "ObjectReference")
        .param("asEventName", "String")
        .trace(id("self"))
        .trace(id("akSource"))
        .trace(id("asEventName"))
}

fn target() -> Vec<PropertyInput> {
    parse_properties(&format!(
        r#"[{{"name": "Target", "type": "object", "value": {{"form_key": "{DOOR}", "alias": -1}}}}]"#
    ))
    .unwrap()
}

/// The door and another reference, both without scripts, and a `Watcher` named `w` registered for
/// `registered` on the door, after its `OnInit` ran.
fn scene(scripts: impl IntoIterator<Item = ObjectBuilder>, registered: &str) -> Harness {
    let mut harness = harness(scripts);
    for key in [DOOR, OTHER] {
        harness.vm.register_form(&host_form(key, "ObjectReference"));
    }
    harness.attach_with("w", "Watcher", &target());
    assert_eq!(
        traces(&harness.run()),
        ["True"],
        "registering for {registered}"
    );
    harness
}

fn marker(harness: &mut Harness, reference: &str, name: &str) -> Vec<String> {
    harness.vm.post_animation_event(&identity(reference), name);
    traces(&harness.run())
}

#[test]
fn a_registered_script_hears_the_marker_once_with_the_sender_and_the_name() {
    let mut harness = scene([watcher("TransitionComplete", [])], "TransitionComplete");

    assert_eq!(
        marker(&mut harness, DOOR, "TransitionComplete"),
        [
            "[Watcher <w>]",
            "[ObjectReference <door>]",
            "TransitionComplete"
        ]
    );
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn the_event_name_matches_case_insensitively_and_arrives_as_the_marker_spells_it() {
    let mut harness = scene([watcher("transitioncomplete", [])], "transitioncomplete");

    assert_eq!(
        marker(&mut harness, DOOR, "TransitionComplete")[2],
        "TransitionComplete"
    );
}

#[test]
fn another_marker_name_is_not_heard() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");

    assert_eq!(marker(&mut harness, DOOR, "Stage3"), Vec::<String>::new());
}

#[test]
fn the_marker_of_another_reference_is_ignored() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");

    assert_eq!(marker(&mut harness, OTHER, "Stage2"), Vec::<String>::new());
}

#[test]
fn the_senders_own_script_hears_nothing_unless_it_registered() {
    let own = script("Door")
        .parent("ObjectReference")
        .function(heard().trace(string("own")));
    let mut harness = scene([own, watcher("Stage2", [])], "Stage2");
    harness.attach(DOOR, "Door");
    harness.run();

    let heard = marker(&mut harness, DOOR, "Stage2");

    assert_eq!(heard.len(), 3, "only the watcher heard it: {heard:?}");
    assert_eq!(heard[0], "[Watcher <w>]");
}

#[test]
fn an_unregistered_instance_no_longer_hears_the_marker() {
    let unregisters = [
        func("OnLoad").method(
            "UnregisterForAnimationEvent",
            id("self"),
            "::nonevar",
            vec![id("::Target_var"), string("stage2")],
        ),
        func("OnLoad").method("UnregisterForAllEvents", id("self"), "::nonevar", vec![]),
    ];
    for unregister in unregisters {
        let mut harness = scene([watcher("Stage2", [unregister])], "Stage2");
        harness.post("OnLoad", "w", &[]);
        harness.run();

        assert_eq!(marker(&mut harness, DOOR, "Stage2"), Vec::<String>::new());
    }
}

#[test]
fn a_detached_instance_loses_its_registration() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");

    harness.vm.detach(&identity("w"));

    assert_eq!(marker(&mut harness, DOOR, "Stage2"), Vec::<String>::new());
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn two_markers_in_a_row_are_heard_in_order() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");
    harness.vm.post_animation_event(&identity(DOOR), "Stage2");
    harness.vm.post_animation_event(&identity(DOOR), "stage2");

    let heard = traces(&harness.run());

    assert_eq!(heard.len(), 6);
    assert_eq!([&heard[2], &heard[5]], ["Stage2", "stage2"]);
}
