//! Animation events: `RegisterForAnimationEvent` and the `OnAnimationEvent` the engine posts when a
//! clip passes a marker.

use crate::audio::test_support::SharedBuffer;
use crate::papyrus::properties::{PropertyInput, parse_properties};
use crate::papyrus::test_pex::{FunctionBuilder, ObjectBuilder, func, id, none, script, string};
use crate::papyrus::test_vm::{FunctionExt, Harness, harness, host_form, identity, traces};
use crate::papyrus::value::Value;
use crate::papyrus::{LatentToken, ScriptEffect};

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

fn registers_on_load() -> FunctionBuilder {
    func("OnLoad").method(
        "RegisterForAnimationEvent",
        id("self"),
        "::nonevar",
        vec![id("::Target_var"), string("Stage2")],
    )
}

fn unregisters_on_load() -> FunctionBuilder {
    func("OnLoad").method(
        "UnregisterForAnimationEvent",
        id("self"),
        "::nonevar",
        vec![id("::Target_var"), string("Stage2")],
    )
}

#[test]
fn two_instances_registered_for_one_marker_each_hear_it_once_in_registration_order() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");
    harness.attach_with("w2", "Watcher", &target());
    assert_eq!(traces(&harness.run()), ["True"]);

    let heard = marker(&mut harness, DOOR, "Stage2");

    assert_eq!(heard.len(), 6, "{heard:?}");
    assert_eq!([&heard[0], &heard[3]], ["[Watcher <w>]", "[Watcher <w2>]"]);
}

#[test]
fn one_instance_unregistering_leaves_the_other_registered() {
    let mut harness = scene([watcher("Stage2", [unregisters_on_load()])], "Stage2");
    harness.attach_with("w2", "Watcher", &target());
    harness.run();
    harness.post("OnLoad", "w", &[]);
    harness.run();

    let heard = marker(&mut harness, DOOR, "Stage2");

    assert_eq!(heard.len(), 3, "{heard:?}");
    assert_eq!(heard[0], "[Watcher <w2>]");
}

#[test]
fn registering_again_is_heard_once_and_registering_after_unregistering_is_heard_again() {
    let mut harness = scene([watcher("Stage2", [registers_on_load()])], "Stage2");
    harness.post("OnLoad", "w", &[]);
    harness.post("OnLoad", "w", &[]);
    harness.run();
    assert_eq!(marker(&mut harness, DOOR, "Stage2").len(), 3, "twice");

    let registers_again = func("OnUnload").method(
        "RegisterForAnimationEvent",
        id("self"),
        "::nonevar",
        vec![id("::Target_var"), string("Stage2")],
    );
    let mut harness = scene(
        [watcher("Stage2", [unregisters_on_load(), registers_again])],
        "Stage2",
    );
    harness.post("OnLoad", "w", &[]);
    harness.run();
    assert_eq!(
        marker(&mut harness, DOOR, "Stage2").len(),
        0,
        "unregistered"
    );
    harness.post("OnUnload", "w", &[]);
    harness.run();
    assert_eq!(
        marker(&mut harness, DOOR, "Stage2").len(),
        3,
        "registered again"
    );
}

#[test]
fn a_marker_with_blanks_around_it_reaches_the_script_registered_for_its_trimmed_name() {
    let mut harness = scene([watcher("Stage2", [])], "Stage2");

    let heard = marker(&mut harness, DOOR, "Stage2 ");

    assert_eq!(heard.len(), 3);
}

#[test]
fn a_registration_with_blanks_around_the_name_hears_the_marker_without_them() {
    let mut harness = scene([watcher(" Stage2\t", [])], " Stage2\t");

    assert_eq!(marker(&mut harness, DOOR, "stage2").len(), 3);
}

#[test]
fn blanks_inside_a_marker_name_make_it_another_event() {
    let mut harness = scene([watcher("Stage 2", [])], "Stage 2");

    assert_eq!(marker(&mut harness, DOOR, "Stage2").len(), 0);
    assert_eq!(marker(&mut harness, DOOR, "stage 2").len(), 3);
}

#[test]
fn unregistering_with_other_blanks_and_case_removes_the_registration() {
    let unregisters_spelled_differently = func("OnLoad").method(
        "UnregisterForAnimationEvent",
        id("self"),
        "::nonevar",
        vec![id("::Target_var"), string(" stage2 ")],
    );
    let mut harness = scene(
        [watcher("Stage2", [unregisters_spelled_differently])],
        "Stage2",
    );
    harness.post("OnLoad", "w", &[]);
    harness.run();

    assert_eq!(marker(&mut harness, DOOR, "Stage2").len(), 0);
}

fn waiter() -> ObjectBuilder {
    script("Waiter").parent("ObjectReference").function(
        func("OnInit")
            .local("ok", "Bool")
            .method(
                "PlayAnimationAndWait",
                id("self"),
                "ok",
                vec![string("Stage2"), string("TransitionComplete")],
            )
            .trace(id("ok")),
    )
}

fn waiting_effect(harness: &mut Harness) -> LatentToken {
    let effects = harness.run();
    assert_eq!(traces(&effects), Vec::<String>::new(), "it does not wait");
    effects
        .into_iter()
        .find_map(|effect| match effect {
            ScriptEffect::PlayAnimationAndWait {
                name,
                event,
                token,
                caller,
                ..
            } => {
                assert_eq!(
                    (name.as_str(), event.as_str(), caller.as_str()),
                    ("Stage2", "TransitionComplete", "Waiter.OnInit")
                );
                Some(token)
            }
            _ => None,
        })
        .expect("the call asks the host to play the clip")
}

#[test]
fn play_animation_and_wait_resumes_with_what_the_host_completes_it_with() {
    for event_came in [true, false] {
        let mut harness = harness([waiter()]);
        harness.attach("w", "Waiter");
        let token = waiting_effect(&mut harness);

        harness
            .vm
            .complete_latent(token, Value::Bool(event_came))
            .unwrap();

        assert_eq!(
            traces(&harness.run()),
            [if event_came { "True" } else { "False" }]
        );
        assert_eq!(harness.vm.stats().errors, 0);
    }
}

const MADE_UP_EVENT: &str = "madeUpEventOne";
const MADE_UP_OTHER_EVENT: &str = "madeUpEventTwo";

fn lines_logged_at(level: &str, run: impl FnOnce()) -> Vec<String> {
    let log = SharedBuffer::default();
    let guard = log.capture(level);
    run();
    drop(guard);
    log.drain().lines().map(str::to_owned).collect()
}

fn lines_about_animation_events(lines: &[String]) -> Vec<&String> {
    lines
        .iter()
        .filter(|line| line.contains("animation event"))
        .collect()
}

#[test]
fn a_player_animation_event_with_listeners_logs_one_line_naming_event_sender_and_count() {
    let mut harness = scene([watcher(MADE_UP_EVENT, [])], MADE_UP_EVENT);
    harness.attach_with("w2", "Watcher", &target());
    harness.run();

    let lines = lines_logged_at("info", || {
        marker(&mut harness, DOOR, MADE_UP_EVENT);
    });

    let own = lines_about_animation_events(&lines);
    assert_eq!(own.len(), 1, "{lines:?}");
    assert!(own[0].contains("INFO"), "{}", own[0]);
    assert!(own[0].contains(&format!("'{MADE_UP_EVENT}'")), "{}", own[0]);
    assert!(own[0].contains(DOOR), "{}", own[0]);
    assert!(
        own[0].contains("2 registered instance(s) notified"),
        "{}",
        own[0]
    );
}

#[test]
fn a_player_animation_event_without_listeners_logs_nothing() {
    let mut harness = scene([watcher(MADE_UP_EVENT, [])], MADE_UP_EVENT);

    let lines = lines_logged_at("info", || {
        marker(&mut harness, DOOR, MADE_UP_OTHER_EVENT);
        marker(&mut harness, OTHER, MADE_UP_EVENT);
    });

    assert_eq!(lines_about_animation_events(&lines), Vec::<&String>::new());
}

#[test]
fn the_delivery_line_counts_the_listeners_of_that_event_and_sender_only() {
    let mut harness = scene([watcher(MADE_UP_EVENT, [])], MADE_UP_EVENT);

    let lines = lines_logged_at("info", || {
        marker(&mut harness, DOOR, MADE_UP_EVENT);
    });

    let own = lines_about_animation_events(&lines);
    assert_eq!(own.len(), 1, "{lines:?}");
    assert!(
        own[0].contains("1 registered instance(s) notified"),
        "{}",
        own[0]
    );
}

#[test]
fn a_registration_logs_one_debug_line_naming_script_event_and_sender() {
    let lines = lines_logged_at("debug", || {
        scene([watcher(MADE_UP_EVENT, [])], MADE_UP_EVENT);
    });

    let own: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("for animation event"))
        .collect();
    assert_eq!(own.len(), 1, "{lines:?}");
    assert!(own[0].contains("DEBUG"), "{}", own[0]);
    assert!(own[0].contains("registered"), "{}", own[0]);
    assert!(own[0].contains("Watcher"), "{}", own[0]);
    assert!(own[0].contains(&format!("'{MADE_UP_EVENT}'")), "{}", own[0]);
    assert!(own[0].contains(DOOR), "{}", own[0]);
}

#[test]
fn a_registration_is_not_logged_at_info() {
    let lines = lines_logged_at("info", || {
        scene([watcher(MADE_UP_EVENT, [])], MADE_UP_EVENT);
    });

    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("for animation event"))
            .count(),
        0,
        "{lines:?}"
    );
}
