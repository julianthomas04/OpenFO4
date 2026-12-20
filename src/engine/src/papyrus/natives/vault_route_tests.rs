//! The door, lock, message, scene and Pip-Boy natives as the scripts of the Vault 111 route call
//! them.

use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

use crate::papyrus::LOG_TARGET;
use crate::papyrus::effects::ScriptEffect;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{
    FunctionBuilder, ObjectBuilder, boolean, float, func, id, int, none, script,
};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, identity, traces};

const CALLER: &str = "RouteCaller";
const ELEVATOR_MENU: &str = "19EDEF:Fallout4.esm";

fn scripts() -> Scripts {
    let mut show = func("Show").native().returns("Int");
    for arg in 1..=9 {
        show = show.param(&format!("arg{arg}"), "Float");
    }
    let global = |name| func(name).native().global();
    Scripts::with_base_types()
        .add(
            script("ObjectReference")
                .parent("Form")
                .function(func("SetOpen").native().param("open", "Bool"))
                .function(
                    func("Lock")
                        .native()
                        .param("locked", "Bool")
                        .param("owner", "Bool"),
                )
                .function(func("IsLocked").native().returns("Bool")),
        )
        .add(
            script("Game")
                .function(global("EnablePipboyHDRMask").param("enable", "Bool"))
                .function(global("ShowPipboyPlugin"))
                .function(global("SetCharGenHUDMode").param("mode", "Int"))
                .function(global("RequestAutoSave")),
        )
        .add(
            script("Message")
                .parent("Form")
                .function(show)
                .function(global("ClearHelpMessages")),
        )
        .add(
            script("Scene")
                .parent("Form")
                .function(func("Start").native())
                .function(func("Stop").native())
                .function(func("IsPlaying").native().returns("Bool")),
        )
}

fn attach(harness: &mut Harness, reference: &str, caller: &str, props: &[(&str, &str, &str)]) {
    let props: Vec<_> = props
        .iter()
        .map(|(name, _, key)| {
            serde_json::json!({
                "name": name, "type": "object", "value": {"form_key": key, "alias": -1},
            })
        })
        .collect();
    harness.attach_with(
        reference,
        caller,
        &parse_properties(&serde_json::to_string(&props).unwrap()).unwrap(),
    );
}

fn caller(name: &str, body: FunctionBuilder, props: &[(&str, &str, &str)]) -> ObjectBuilder {
    let mut builder = script(name).parent("ObjectReference").function(body);
    for &(name, ty, _) in props {
        let variable = format!("::{name}_var");
        builder = builder
            .variable(&variable, ty, none())
            .auto_property(name, ty, &variable);
    }
    builder
}

fn harness(body: FunctionBuilder, props: &[(&str, &str, &str)]) -> Harness {
    let mut harness = Harness::new(scripts().add(caller(CALLER, body, props)));
    attach(&mut harness, REF, CALLER, props);
    harness
}

fn assert_no_errors(harness: &Harness) {
    let stats = harness.vm.stats();
    assert_eq!(stats.errors_by_kind, []);
    assert!(
        stats.unbound_natives.is_empty(),
        "{:?}",
        stats.unbound_natives
    );
}

#[derive(Default)]
struct LogMessage(String);

impl Visit for LogMessage {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

type Messages = Mutex<Vec<(Level, String)>>;

/// The messages of one log target, or of every target.
struct Capture(Arc<Messages>, Option<&'static str>);

impl<S: Subscriber> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if self
            .1
            .is_none_or(|target| event.metadata().target() == target)
        {
            let mut message = LogMessage::default();
            event.record(&mut message);
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), message.0));
        }
    }
}

fn run_with_logs(harness: &mut Harness) -> (Vec<ScriptEffect>, Vec<(Level, String)>) {
    run_capturing(harness, Some(LOG_TARGET))
}

fn run_capturing(
    harness: &mut Harness,
    target: Option<&'static str>,
) -> (Vec<ScriptEffect>, Vec<(Level, String)>) {
    let messages = Arc::new(Messages::default());
    let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&messages), target));
    let effects = tracing::subscriber::with_default(subscriber, || harness.run());
    let messages = std::mem::take(&mut *messages.lock().unwrap());
    (effects, messages)
}

fn warnings(logs: &[(Level, String)]) -> Vec<&str> {
    logs.iter()
        .filter(|(level, _)| *level == Level::WARN)
        .map(|(_, text)| text.as_str())
        .collect()
}

#[test]
fn set_open_emits_the_requested_target_in_script_order() {
    let mut harness = harness(
        func("OnInit")
            .method("SetOpen", id("self"), "::nonevar", vec![boolean(true)])
            .method("SetOpen", id("self"), "::nonevar", vec![boolean(true)])
            .method("SetOpen", id("self"), "::nonevar", vec![boolean(false)]),
        &[],
    );

    assert_eq!(
        harness.run(),
        [true, true, false].map(|open| ScriptEffect::SetOpen {
            target: identity(REF),
            open
        })
    );
    assert_no_errors(&harness);
}

#[test]
fn is_locked_reads_back_what_lock_wrote_for_that_reference_only() {
    let lock = |body: FunctionBuilder, locked: bool| {
        body.method(
            "Lock",
            id("self"),
            "::nonevar",
            vec![boolean(locked), boolean(false)],
        )
    };
    let read = |body: FunctionBuilder, reference: &str| {
        body.method("IsLocked", id(reference), "result", vec![])
            .trace(id("result"))
    };
    let body = func("OnInit").local("result", "Bool");
    let body = read(lock(body, true), "self");
    let body = read(body, "::Other_var");
    let body = read(lock(body, false), "self");
    let mut harness = harness(body, &[("Other", "ObjectReference", "other")]);

    let (effects, logs) = run_with_logs(&mut harness);

    assert_eq!(traces(&effects), ["True", "False", "False"]);
    assert_eq!(
        warnings(&logs),
        [
            "ObjectReference.IsLocked on other from RouteCaller: no script set its lock and the engine reads no lock data; reports unlocked"
        ]
    );
    assert_no_errors(&harness);
}

#[test]
fn is_locked_without_a_recorded_lock_reports_unlocked_and_warns_once_per_reference() {
    let read = |body: FunctionBuilder| {
        body.method("IsLocked", id("self"), "result", vec![])
            .trace(id("result"))
    };
    let mut harness = harness(read(read(func("OnInit").local("result", "Bool"))), &[]);

    let (effects, logs) = run_with_logs(&mut harness);

    assert_eq!(traces(&effects), ["False", "False"]);
    assert_eq!(warnings(&logs).len(), 1, "{logs:?}");
    assert_no_errors(&harness);
}

fn assert_stand_in(body: FunctionBuilder, props: &[(&str, &str, &str)], expected: &str) {
    let mut harness = harness(body.trace(int(1)), props);
    let (effects, logs) = run_with_logs(&mut harness);

    assert_eq!(traces(&effects), ["1"]);
    assert_eq!(effects.len(), 1);
    assert_eq!(
        logs.iter()
            .filter(|(level, message)| *level == Level::INFO && message == expected)
            .count(),
        1,
        "{logs:?}"
    );
    assert_no_errors(&harness);
}

#[test]
fn enable_pipboy_hdr_mask_logs_what_it_cannot_do() {
    assert_stand_in(
        func("OnInit").global_call(
            "Game",
            "EnablePipboyHDRMask",
            "::nonevar",
            vec![boolean(false)],
        ),
        &[],
        "Game.EnablePipboyHDRMask(false): no Pip-Boy HDR mask",
    );
}

#[test]
fn show_pipboy_plugin_logs_what_it_cannot_do() {
    assert_stand_in(
        func("OnInit").global_call("Game", "ShowPipboyPlugin", "::nonevar", vec![]),
        &[],
        "Game.ShowPipboyPlugin: no Pip-Boy plugin sequence",
    );
}

#[test]
fn clear_help_messages_logs_what_it_cannot_do() {
    assert_stand_in(
        func("OnInit").global_call("Message", "ClearHelpMessages", "::nonevar", vec![]),
        &[],
        "Message.ClearHelpMessages: no help-message UI",
    );
}

#[test]
fn set_char_gen_hud_mode_logs_that_the_hud_stays_standard() {
    assert_stand_in(
        func("OnInit").global_call("Game", "SetCharGenHUDMode", "::nonevar", vec![int(0)]),
        &[],
        "Game.SetCharGenHUDMode(0): the HUD has no character creation mode and stays standard",
    );
}

#[test]
fn request_auto_save_logs_once_per_session_that_nothing_is_saved() {
    let mut harness = harness(
        func("OnInit")
            .global_call("Game", "RequestAutoSave", "::nonevar", vec![])
            .global_call("Game", "RequestAutoSave", "::nonevar", vec![]),
        &[],
    );

    let (_, logs) = run_capturing(&mut harness, None);

    assert_eq!(
        logs.iter()
            .filter(|(level, message)| *level == Level::INFO
                && message.starts_with("Game.RequestAutoSave: no save system"))
            .count(),
        1,
        "{logs:?}"
    );
    assert_no_errors(&harness);
}

const SCENE: &str = "01F0F4:Fallout4.esm";

fn is_playing(body: FunctionBuilder, result: &str) -> FunctionBuilder {
    body.ensure_local(result, "Bool")
        .method("IsPlaying", id("::Scene_var"), result, vec![])
        .trace(id(result))
}

#[test]
fn scene_start_and_stop_reach_the_quest_system_and_is_playing_reads_it_back() {
    let start = func("OnInit").method("Start", id("::Scene_var"), "::nonevar", vec![]);
    let stop = is_playing(start, "started").method("Stop", id("::Scene_var"), "::nonevar", vec![]);
    let mut harness = harness(is_playing(stop, "stopped"), &[("Scene", "Scene", SCENE)]);
    harness.quests.scenes.insert(SCENE.to_owned(), false);

    assert_eq!(traces(&harness.run()), ["True", "False"]);
    assert_no_errors(&harness);
}

#[test]
fn scene_start_on_a_scene_the_quest_system_does_not_know_is_a_script_error() {
    let mut harness = harness(
        func("OnInit").method("Start", id("::Scene_var"), "::nonevar", vec![]),
        &[("Scene", "Scene", SCENE)],
    );

    harness.run();

    assert_eq!(
        harness.vm.stats().errors_by_kind,
        [("A native function failed", 1)]
    );
}

fn show(body: FunctionBuilder, message: &str) -> FunctionBuilder {
    body.ensure_local("choice", "Int")
        .method("Show", id(message), "choice", vec![float(0.0); 9])
        .trace(id("choice"))
}

#[test]
fn show_answers_the_vault_elevator_menu_with_its_done_button_every_time() {
    let mut harness = harness(
        show(show(func("OnInit"), "::Message_var"), "::Message_var"),
        &[("Message", "Message", ELEVATOR_MENU)],
    );

    let (effects, logs) = run_with_logs(&mut harness);

    assert_eq!(traces(&effects), ["2", "2"]);
    assert_eq!(warnings(&logs), Vec::<&str>::new());
    assert_no_errors(&harness);
}

#[test]
fn show_returns_not_shown_and_warns_once_per_message_naming_the_first_caller() {
    let combat = ("Combat", "Message", "225F7B:Fallout4.esm");
    let other = ("Other", "Message", "19EDEF:Another.esm");
    let first = show(show(func("OnInit"), "::Combat_var"), "::Combat_var");
    let second = show(show(func("OnInit"), "::Combat_var"), "::Other_var");
    let mut harness = Harness::new(scripts().add(caller(CALLER, first, &[combat])).add(caller(
        "OtherCaller",
        second,
        &[combat, other],
    )));
    attach(&mut harness, REF, CALLER, &[combat]);
    let (first_effects, mut logs) = run_with_logs(&mut harness);
    attach(&mut harness, "other-ref", "OtherCaller", &[combat, other]);
    let (second_effects, second_logs) = run_with_logs(&mut harness);
    logs.extend(second_logs);

    assert_eq!(traces(&first_effects), ["-1", "-1"]);
    assert_eq!(traces(&second_effects), ["-1", "-1"]);
    assert_eq!(
        warnings(&logs),
        [
            "Message.Show on 225F7B:Fallout4.esm from RouteCaller: returns -1; no message-box UI and no answer for it",
            "Message.Show on 19EDEF:Another.esm from OtherCaller: returns -1; no message-box UI and no answer for it",
        ]
    );
    assert_no_errors(&harness);
}

fn assert_invalid_method_receivers(wrong_form: bool, error: &str) {
    for (name, args) in [
        ("SetOpen", vec![boolean(true)]),
        ("Lock", vec![boolean(true), boolean(false)]),
        ("IsLocked", vec![]),
        ("Show", vec![float(0.0); 9]),
        ("Start", vec![]),
        ("Stop", vec![]),
    ] {
        let props = [("Keyword", "Keyword", "not-a-reference-scene-or-message")];
        let receiver = if wrong_form {
            id("::Keyword_var")
        } else {
            none()
        };
        let mut harness = harness(
            func("OnInit")
                .method(name, receiver, "::nonevar", args)
                .trace(int(1)),
            &props,
        );

        let effects = harness.run();

        assert_eq!(effects.len(), 1, "{name}: {effects:?}");
        assert_eq!(traces(&effects), ["1"], "{name}");
        assert_eq!(harness.vm.stats().errors_by_kind, [(error, 1)], "{name}");
    }
}

#[test]
fn instance_natives_refuse_none_receivers() {
    assert_invalid_method_receivers(
        false,
        "Cannot call _() on a None object, aborting function call",
    );
}

#[test]
fn instance_natives_refuse_wrong_form_types() {
    assert_invalid_method_receivers(true, "Unable to call _ - the object has no such function");
}
