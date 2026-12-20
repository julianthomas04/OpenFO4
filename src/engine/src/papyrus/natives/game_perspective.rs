use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};

natives! {
    "Game"."ForceFirstPerson" => force_first_person,
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn force_first_person(_call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    tracing::debug!(
        target: crate::papyrus::LOG_TARGET,
        "Game.ForceFirstPerson: the walking view is already first person"
    );
    Ok(done())
}

#[cfg(test)]
mod tests {
    use crate::papyrus::effects::{FadeColour, ScreenFadeRequest, ScriptEffect};
    use crate::papyrus::test_pex::{boolean, float, func, id, script, string};
    use crate::papyrus::test_vm::{AMPLE_BUDGET, FunctionExt, Harness, REF, Scripts, identity};

    #[test]
    fn finished_answer_forces_first_person_then_starts_the_ride_and_defers_the_fade() {
        let body = func("OnInit")
            .local("playing", "Bool")
            .global_call("Game", "ForceFirstPerson", "::nonevar", vec![])
            .method(
                "PlayAnimation",
                id("self"),
                "playing",
                vec![string("stage3")],
            )
            .global_call("Utility", "Wait", "::nonevar", vec![float(5.0)])
            .global_call(
                "Game",
                "FadeOutGame",
                "::nonevar",
                vec![
                    boolean(true),
                    boolean(true),
                    float(0.5),
                    float(1.0),
                    boolean(true),
                ],
            );
        let mut harness = Harness::new(
            Scripts::with_base_types().add(
                script("CameraCaller")
                    .parent("ObjectReference")
                    .function(body),
            ),
        );
        harness.attach(REF, "CameraCaller");

        assert_eq!(
            harness.run(),
            [ScriptEffect::PlayAnimation {
                target: identity(REF),
                name: "stage3".into(),
            },],
        );
        assert_eq!(harness.run_for(4.0, AMPLE_BUDGET), []);
        assert_eq!(
            harness.run_for(1.0, AMPLE_BUDGET),
            [ScriptEffect::FadeScreen(ScreenFadeRequest {
                fading_out: true,
                colour: FadeColour::Black,
                delay_seconds: 0.5,
                duration_seconds: 1.0,
                stay_faded: true,
            })],
        );
        let stats = harness.vm.stats();
        assert_eq!(stats.errors, 0);
        assert!(stats.unbound_natives.is_empty());
    }
}
