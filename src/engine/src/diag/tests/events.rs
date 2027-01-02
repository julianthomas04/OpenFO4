//! The lines of the event channels and the choices that feed the activate line.

use crate::audio::HudSoundEvent;
use crate::diag::events::{
    ActivateOutcome, CloseSource, ControlsLive, KeyPress, Synthetic, activate_line,
    activate_trace_line, aimed_outcome, dropped_outcome, pipboy_close_line, quest_sound_line,
    stage_line, trace_activate,
};
use crate::diag::test_support::{infos, only, with_config};
use crate::diag::{Channel, DiagnosticsConfig};

#[derive(Debug)]
enum Source {
    Set,
}

const REF: &str = "0000AB:Test.esm";

const FRESH: KeyPress = KeyPress {
    pressed: true,
    repeat: false,
};
const RELEASE: KeyPress = KeyPress {
    pressed: false,
    repeat: false,
};
const REPEAT: KeyPress = KeyPress {
    pressed: true,
    repeat: true,
};

#[test]
fn the_activate_line_has_the_documented_shape() {
    for (outcome, text) in [
        (ActivateOutcome::Preview, "preview"),
        (ActivateOutcome::InputOff, "input-off"),
        (ActivateOutcome::ContainerScreen, "container-screen"),
        (ActivateOutcome::ScriptDisabled, "script-disabled"),
        (ActivateOutcome::NotLive, "not-live"),
        (ActivateOutcome::Synthetic, "synthetic"),
        (ActivateOutcome::Carrying, "carrying"),
        (ActivateOutcome::Nothing, "nothing"),
    ] {
        assert_eq!(
            activate_line(&outcome, None),
            format!("activate: press outcome={text} ref=none")
        );
    }
    assert_eq!(
        activate_line(&ActivateOutcome::Aimed("Activatable".to_owned()), Some(REF)),
        "activate: press outcome=aimed:Activatable ref=0000AB:Test.esm"
    );
    assert_eq!(
        activate_line(&ActivateOutcome::Nothing, Some(REF)),
        "activate: press outcome=nothing ref=0000AB:Test.esm"
    );
}

#[test]
fn only_a_fresh_press_of_the_activate_key_makes_a_line() {
    let outcome = ActivateOutcome::Nothing;
    let expected = Some("activate: press outcome=nothing ref=none".to_owned());

    assert_eq!(activate_trace_line(true, FRESH, &outcome, None), expected);
    assert_eq!(activate_trace_line(false, FRESH, &outcome, None), None);
    assert_eq!(activate_trace_line(true, RELEASE, &outcome, None), None);
    assert_eq!(activate_trace_line(true, REPEAT, &outcome, None), None);
}

#[test]
fn a_press_the_carry_controls_refused_is_not_live_or_synthetic() {
    let outcome = |live, synthetic| dropped_outcome(ControlsLive(live), Synthetic(synthetic));

    assert_eq!(outcome(false, false), Some(ActivateOutcome::NotLive));
    assert_eq!(outcome(false, true), Some(ActivateOutcome::NotLive));
    assert_eq!(outcome(true, true), Some(ActivateOutcome::Synthetic));
    assert_eq!(outcome(true, false), None);
}

#[test]
fn the_pipboy_stage_and_quest_sound_lines_have_the_documented_shape() {
    assert_eq!(
        pipboy_close_line(CloseSource::TabRelease),
        "pipboy-close: source=tab-release"
    );
    assert_eq!(
        pipboy_close_line(CloseSource::KeyTable),
        "pipboy-close: source=key-table"
    );
    assert_eq!(
        stage_line("000801:Test.esm", 10, Source::Set),
        "stage: quest=000801:Test.esm stage=10 source=Set"
    );
    assert_eq!(
        quest_sound_line(HudSoundEvent::QuestStarted),
        "quest-sound: event=QuestStarted"
    );
}

#[test]
fn a_carried_body_is_not_reported_as_an_aim() {
    assert_eq!(
        aimed_outcome(true, Some("Activatable")),
        ActivateOutcome::Carrying
    );
    assert_eq!(aimed_outcome(true, None), ActivateOutcome::Carrying);
    assert_eq!(aimed_outcome(false, None), ActivateOutcome::Nothing);
    assert_eq!(
        aimed_outcome(false, Some("Container")),
        ActivateOutcome::Aimed("Container".to_owned())
    );
}

#[test]
fn trace_activate_writes_one_line_for_a_fresh_press_only() {
    let _guard = with_config(only(Channel::Activate));
    let write = |is_key: bool, press: KeyPress| {
        infos(|| {
            trace_activate(is_key, press, &ActivateOutcome::Nothing, || {
                Some(REF.to_owned())
            });
        })
    };

    assert_eq!(
        write(true, FRESH),
        ["activate: press outcome=nothing ref=0000AB:Test.esm"]
    );
    assert_eq!(write(true, REPEAT), Vec::<String>::new());
    assert_eq!(write(false, FRESH), Vec::<String>::new());
    assert_eq!(write(true, RELEASE), Vec::<String>::new());
}

#[test]
fn trace_activate_with_the_channel_off_writes_nothing_and_looks_nothing_up() {
    let _guard = with_config(DiagnosticsConfig::default());
    let mut looked_up = false;

    let logged = infos(|| {
        trace_activate(true, FRESH, &ActivateOutcome::Nothing, || {
            looked_up = true;
            None
        });
    });

    assert_eq!(logged, Vec::<String>::new());
    assert!(!looked_up, "the aimed ref costs a ray pick");
}

#[test]
fn physics_contact_events_obey_the_channel() {
    use crate::diag::emit_event;
    let line = "physics-player: step=1 feet=(0.00,0.00,0.00)";
    {
        let _guard = with_config(DiagnosticsConfig::default());
        assert_eq!(
            infos(|| emit_event(Channel::PhysicsContact, line)),
            [] as [String; 0]
        );
    }
    let _guard = with_config(only(Channel::PhysicsContact));
    assert_eq!(infos(|| emit_event(Channel::PhysicsContact, line)), [line]);
}
