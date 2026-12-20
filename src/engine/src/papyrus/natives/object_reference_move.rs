use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::effects::ScriptEffect;

natives! {
    "ObjectReference"."MoveTo" => move_to,
}

fn move_to(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let subject = call.self_identity()?;
    let target = call.identity(call.some_object(0)?);
    let offset = [call.float(1)?, call.float(2)?, call.float(3)?];
    call.emit(ScriptEffect::MoveReference {
        subject,
        target,
        offset,
        match_rotation: call.bool(4)?,
    });
    Ok(done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papyrus::test_pex::{boolean, float, func, id, none, script};
    use crate::papyrus::test_vm::{AMPLE_BUDGET, FunctionExt, Harness, REF, Scripts, identity};

    #[test]
    fn appearance_answer_fades_and_waits_before_moving() {
        let body = func("OnInit")
            .global_call(
                "Game",
                "FadeOutGame",
                "::nonevar",
                vec![
                    boolean(true),
                    boolean(true),
                    float(0.0),
                    float(1.0),
                    boolean(true),
                ],
            )
            .global_call("Utility", "Wait", "::nonevar", vec![float(2.0)])
            .method(
                "MoveTo",
                id("self"),
                "::nonevar",
                vec![
                    id("self"),
                    float(0.0),
                    float(0.0),
                    float(0.0),
                    boolean(true),
                ],
            );
        let mut harness = Harness::new(
            Scripts::with_base_types().add(
                script("Appearance")
                    .parent("ObjectReference")
                    .function(body),
            ),
        );
        harness.attach(REF, "Appearance");

        assert!(matches!(
            harness.run().as_slice(),
            [ScriptEffect::FadeScreen(_)]
        ));
        assert_eq!(harness.run_for(1.0, AMPLE_BUDGET), []);
        assert_eq!(
            harness.run_for(1.0, AMPLE_BUDGET),
            [ScriptEffect::MoveReference {
                subject: identity(REF),
                target: identity(REF),
                offset: [0.0; 3],
                match_rotation: true,
            }],
        );
    }

    #[test]
    fn a_none_destination_reports_a_native_failure_without_moving() {
        let body = func("OnInit").method(
            "MoveTo",
            id("self"),
            "::nonevar",
            vec![none(), float(0.0), float(0.0), float(0.0), boolean(true)],
        );
        let mut harness = Harness::new(
            Scripts::with_base_types().add(script("A").parent("ObjectReference").function(body)),
        );
        harness.attach(REF, "A");

        assert_eq!(harness.run(), []);
        let stats = harness.vm.stats();
        assert_eq!(stats.errors, 1);
        assert!(stats.unbound_natives.is_empty());
    }
}
