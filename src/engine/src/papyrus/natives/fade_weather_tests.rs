//! `Game.FadeOutGame` and `Weather.ForceActive` as the scripts of the first quest call them.

use crate::papyrus::effects::{FadeColour, ScreenFadeRequest, ScriptEffect};
use crate::papyrus::properties::parse_properties;
use crate::papyrus::test_pex::{
    FunctionBuilder, ObjectBuilder, boolean, float, func, id, none, script,
};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, identity, traces};

const WEATHER: &str = "02B52A:Fallout4.esm";

/// `OnInit` = `body`, with the property `TheWeather` typed `Weather`.
fn user(body: FunctionBuilder) -> ObjectBuilder {
    script("T")
        .parent("ObjectReference")
        .variable("::TheWeather_var", "Weather", none())
        .auto_property("TheWeather", "Weather", "::TheWeather_var")
        .function(body)
}

fn run(body: FunctionBuilder) -> (Harness, Vec<ScriptEffect>) {
    let mut harness = Harness::new(Scripts::with_base_types().add(user(body)));
    let properties = parse_properties(&format!(
        r#"[{{"name": "TheWeather", "type": "object", "value": {{"form_key": "{WEATHER}", "alias": -1}}}}]"#
    ))
    .unwrap();
    harness.attach_with(REF, "T", &properties);
    let effects = harness.run();
    (harness, effects)
}

fn fade_call(
    body: FunctionBuilder,
    (fading_out, black, delay, duration, stay): (bool, bool, f32, f32, bool),
) -> FunctionBuilder {
    body.global_call(
        "Game",
        "FadeOutGame",
        "::nonevar",
        vec![
            boolean(fading_out),
            boolean(black),
            float(delay),
            float(duration),
            boolean(stay),
        ],
    )
}

fn requested(effects: &[ScriptEffect]) -> Vec<ScreenFadeRequest> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            ScriptEffect::FadeScreen(request) => Some(*request),
            _ => None,
        })
        .collect()
}

fn request(
    fading_out: bool,
    colour: FadeColour,
    delay_seconds: f32,
    duration_seconds: f32,
    stay_faded: bool,
) -> ScreenFadeRequest {
    ScreenFadeRequest {
        fading_out,
        colour,
        delay_seconds,
        duration_seconds,
        stay_faded,
    }
}

#[test]
fn the_vault_exit_trigger_fades_in_from_black_after_a_delay() {
    let (harness, effects) = run(fade_call(func("OnInit"), (false, true, 2.0, 0.5, false)));

    assert_eq!(
        requested(&effects),
        [request(false, FadeColour::Black, 2.0, 0.5, false)]
    );
    assert_eq!(harness.vm.stats().errors, 0);
}

#[test]
fn a_fade_out_that_stays_faded_carries_every_argument() {
    let (_, effects) = run(fade_call(func("OnInit"), (true, true, 0.5, 1.0, true)));

    assert_eq!(
        requested(&effects),
        [request(true, FadeColour::Black, 0.5, 1.0, true)]
    );
}

#[test]
fn a_fade_that_is_not_black_goes_to_white_as_the_nuke_flash_does() {
    let body = fade_call(func("OnInit"), (true, false, 0.0, 10.0, false));
    let (_, effects) = run(fade_call(body, (false, false, 2.0, 10.0, false)));

    assert_eq!(
        requested(&effects),
        [
            request(true, FadeColour::White, 0.0, 10.0, false),
            request(false, FadeColour::White, 2.0, 10.0, false),
        ]
    );
}

#[test]
fn negative_times_count_as_none() {
    let (_, effects) = run(fade_call(func("OnInit"), (true, true, -1.0, -0.5, false)));

    assert_eq!(
        requested(&effects),
        [request(true, FadeColour::Black, 0.0, 0.0, false)]
    );
}

#[test]
fn a_fade_does_not_make_the_script_wait() {
    let body = fade_call(func("OnInit"), (true, true, 5.0, 5.0, true)).trace(id("self"));

    let (_, effects) = run(body);

    assert_eq!(requested(&effects).len(), 1);
    assert_eq!(
        traces(&effects).len(),
        1,
        "the script went on in the same run"
    );
}

#[test]
fn force_active_names_the_weather_of_the_property_and_holds_only_when_asked() {
    for hold in [false, true] {
        let body = func("OnInit").method(
            "ForceActive",
            id("::TheWeather_var"),
            "::nonevar",
            vec![boolean(hold)],
        );

        let (harness, effects) = run(body);

        assert_eq!(
            effects,
            [ScriptEffect::ForceWeather {
                weather: identity(WEATHER),
                hold
            }]
        );
        assert_eq!(harness.vm.stats().errors, 0);
    }
}

#[test]
fn a_time_that_is_not_finite_makes_the_call_do_nothing_whichever_argument_it_is_in_and_every_time()
{
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for (delay, duration) in [(bad, 1.0), (1.0, bad)] {
            let body = fade_call(func("OnInit"), (true, true, delay, duration, true));
            let (harness, effects) = run(fade_call(body, (true, true, 0.5, 1.0, true)));

            assert_eq!(
                requested(&effects),
                [request(true, FadeColour::Black, 0.5, 1.0, true)],
                "delay {delay}, duration {duration}: only the finite call counts"
            );
            assert_eq!(
                harness.vm.stats().errors,
                1,
                "the refused call is a script error and the script goes on"
            );
        }
    }
}

#[test]
fn every_refused_call_raises_a_script_error_not_only_the_first() {
    let body = fade_call(func("OnInit"), (true, true, f32::NAN, 1.0, true));
    let (harness, effects) = run(fade_call(body, (false, true, 1.0, f32::INFINITY, false)));

    assert_eq!(requested(&effects), []);
    let stats = harness.vm.stats();
    assert_eq!(stats.errors, 2);
    assert_eq!(stats.errors_by_kind, [("A native function failed", 2)]);
}
