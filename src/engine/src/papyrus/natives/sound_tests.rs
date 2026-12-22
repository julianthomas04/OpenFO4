//! The `Sound` natives: what a script gets back at once and what the host is asked to do.

use crate::papyrus::effects::ScriptEffect;
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{
    FunctionBuilder, ObjectBuilder, float, func, id, int, none, script,
};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, traces};
use crate::papyrus::value::Value;
use crate::papyrus::{LatentToken, UnknownLatent};

const SOUND: &str = "snd";
const SCRIPT: &str = "T";

fn user(body: FunctionBuilder) -> ObjectBuilder {
    script(SCRIPT)
        .parent("ObjectReference")
        .variable("::TheSound_var", "Sound", none())
        .auto_property("TheSound", "Sound", "::TheSound_var")
        .function(body)
}

fn sound() -> crate::papyrus::pex::Value {
    id("::TheSound_var")
}

fn harness_of(body: FunctionBuilder) -> Harness {
    let mut harness = Harness::new(Scripts::with_base_types().add(user(body)));
    let properties = parse_properties(&format!(
        r#"[{{"name": "TheSound", "type": "object", "value": {{"form_key": "{SOUND}", "alias": -1}}}}]"#
    ))
    .unwrap();
    harness.attach_with(REF, SCRIPT, &properties);
    harness
}

fn refused(body: FunctionBuilder) -> Harness {
    let mut harness = harness_of(body);
    harness.sounds.refused.insert(SOUND.to_owned());
    harness
}

fn played(harness: &Harness) -> Vec<(String, String, Option<String>, i32)> {
    harness.sounds.played.clone()
}

fn play_body() -> FunctionBuilder {
    func("OnInit")
        .local("playing", "Int")
        .method("Play", sound(), "playing", vec![id("self")])
        .trace(id("playing"))
}

#[test]
fn play_answers_the_id_of_the_instance_and_asks_the_host_to_play_it_at_the_source() {
    let mut harness = harness_of(play_body());

    let effects = harness.run();

    assert_eq!(traces(&effects), ["1"]);
    assert_eq!(
        played(&harness),
        [(SCRIPT.to_owned(), SOUND.to_owned(), Some(REF.to_owned()), 1)]
    );
}

#[test]
fn a_play_the_host_cannot_start_answers_zero() {
    let mut harness = refused(play_body());

    let effects = harness.run();

    assert_eq!(traces(&effects), ["0"]);
    assert_eq!(played(&harness), []);
}

#[test]
fn every_play_gets_the_id_the_host_gave() {
    let mut harness = harness_of(
        func("OnInit")
            .local("first", "Int")
            .local("second", "Int")
            .method("Play", sound(), "first", vec![id("self")])
            .method("Play", sound(), "second", vec![id("self")])
            .trace(id("first"))
            .trace(id("second")),
    );

    assert_eq!(traces(&harness.run()), ["1", "2"]);
}

#[test]
fn a_play_without_a_source_sounds_at_the_listener() {
    let mut harness = harness_of(func("OnInit").local("playing", "Int").method(
        "Play",
        sound(),
        "playing",
        vec![none()],
    ));

    harness.run();

    assert_eq!(
        played(&harness),
        [(SCRIPT.to_owned(), SOUND.to_owned(), None, 1)]
    );
}

#[test]
fn stop_and_volume_name_the_id_a_play_answered() {
    let mut harness = harness_of(
        func("OnInit")
            .local("playing", "Int")
            .method("Play", sound(), "playing", vec![id("self")])
            .global_call(
                "Sound",
                "SetInstanceVolume",
                "::nonevar",
                vec![id("playing"), float(0.5)],
            )
            .global_call("Sound", "StopInstance", "::nonevar", vec![id("playing")]),
    );

    harness.run();

    assert_eq!(harness.sounds.volumes, [(1, 0.5)]);
    assert_eq!(harness.sounds.stopped, [1]);
}

#[test]
fn a_stop_tells_the_waits_of_the_instance() {
    let mut harness =
        harness_of(func("OnInit").global_call("Sound", "StopInstance", "::nonevar", vec![int(5)]));

    let effects = harness.run();

    assert!(effects.contains(&ScriptEffect::SoundStopped { id: 5 }));
}

#[test]
fn stopping_an_id_no_play_answered_is_passed_on_for_the_host_to_ignore() {
    let mut harness = harness_of(func("OnInit").global_call(
        "Sound",
        "StopInstance",
        "::nonevar",
        vec![int(999)],
    ));

    harness.run();

    assert_eq!(harness.sounds.stopped, [999]);
}

fn wait_body() -> FunctionBuilder {
    func("OnInit")
        .local("played", "Bool")
        .method("PlayAndWait", sound(), "played", vec![id("self")])
        .trace(id("played"))
}

fn waiting() -> (Harness, LatentToken) {
    let mut harness = harness_of(wait_body());
    let effects = harness.run();
    assert_eq!(traces(&effects), Vec::<String>::new());
    let token = effects
        .iter()
        .find_map(|effect| match effect {
            ScriptEffect::SoundWait { token, seconds, .. } => {
                assert_eq!(*seconds, Some(1.0));
                Some(*token)
            }
            _ => None,
        })
        .expect("the wait is announced with its length");
    (harness, token)
}

#[test]
fn play_and_wait_holds_the_script_until_the_host_completes_it_with_the_answer() {
    for answer in [true, false] {
        let (mut harness, token) = waiting();

        assert_eq!(
            harness.vm.complete_latent(token, Value::Bool(answer)),
            Ok(())
        );

        assert_eq!(
            traces(&harness.run()),
            [if answer { "True" } else { "False" }]
        );
    }
}

#[test]
fn play_and_wait_announces_the_length_a_looping_sound_does_not_have() {
    let mut harness = harness_of(wait_body());
    harness.sounds.lengths.insert(SOUND.to_owned(), None);

    let effects = harness.run();

    assert!(matches!(
        effects.as_slice(),
        [ScriptEffect::SoundWait { seconds: None, .. }]
    ));
}

#[test]
fn play_and_wait_for_a_sound_that_cannot_start_answers_false_at_once() {
    let mut harness = refused(wait_body());

    let effects = harness.run();

    assert_eq!(traces(&effects), ["False"]);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ScriptEffect::SoundWait { .. }))
    );
}

#[test]
fn a_wait_cannot_be_completed_twice() {
    let (mut harness, token) = waiting();
    harness
        .vm
        .complete_latent(token, Value::Bool(true))
        .unwrap();

    assert_eq!(
        harness.vm.complete_latent(token, Value::Bool(true)),
        Err(UnknownLatent(token))
    );
}
