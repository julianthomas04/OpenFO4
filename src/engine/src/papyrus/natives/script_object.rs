//! `ScriptObject`: timers of a script instance, custom events and registrations for other
//! objects' events. `GotoState` and `GetState` are
//! not native: the game's `ScriptObject` implements them in script over the implicit `::State`
//! variable.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::events::{Delivery, Handler};
use crate::papyrus::name::Name;
use crate::papyrus::object::{FormHandle, InstanceId};
use crate::papyrus::registrations::Registry;
use crate::papyrus::value::Value;

const SCRIPT: &str = "ScriptObject";

pub(super) const NATIVES: &[NativeEntry] = &[
    NativeEntry {
        script: SCRIPT,
        function: "StartTimer",
        call: start_timer,
    },
    NativeEntry {
        script: SCRIPT,
        function: "CancelTimer",
        call: cancel_timer,
    },
    NativeEntry {
        script: SCRIPT,
        function: "SendCustomEvent",
        call: send_custom_event,
    },
    NativeEntry {
        script: SCRIPT,
        function: "RegisterForCustomEvent",
        call: register_for_custom_event,
    },
    NativeEntry {
        script: SCRIPT,
        function: "UnregisterForCustomEvent",
        call: unregister_for_custom_event,
    },
    NativeEntry {
        script: SCRIPT,
        function: "UnregisterForAllCustomEvents",
        call: unregister_for_all_custom_events,
    },
    NativeEntry {
        script: SCRIPT,
        function: "RegisterForRemoteEvent",
        call: register_for_remote_event,
    },
    NativeEntry {
        script: SCRIPT,
        function: "UnregisterForRemoteEvent",
        call: unregister_for_remote_event,
    },
    NativeEntry {
        script: SCRIPT,
        function: "UnregisterForAllRemoteEvents",
        call: unregister_for_all_remote_events,
    },
    NativeEntry {
        script: SCRIPT,
        function: "UnregisterForAllEvents",
        call: unregister_for_all_events,
    },
];

/// `StartTimer(float afInterval, int aiTimerID = 0)`; a running timer with the same id is
/// replaced.
fn start_timer(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let instance = call.self_instance()?;
    let (seconds, id) = (call.float(0)?, call.int(1)?);
    if !call.world.start_timer(instance, id, seconds) {
        return Err(NativeError::NoInstance);
    }
    Ok(done())
}

/// `CancelTimer(int aiTimerID = 0)`
fn cancel_timer(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let instance = call.self_instance()?;
    let id = call.int(0)?;
    if !call.world.cancel_timer(instance, id) {
        return Err(NativeError::NoInstance);
    }
    Ok(done())
}

/// `SendCustomEvent(CustomEventName asEvent, Var[] akArgs = None)`: every instance registered for
/// the event of this object runs its handler `(akSender, akArgs)` on a stack of its own. The call
/// does not wait for them. The compiler passes the event name as `<sending script>_<Event>`.
///
/// ASSUMED: registrants get the event in the order they registered, and all of them get the same
/// `akArgs` array (arrays are passed by reference), not copies.
fn send_custom_event(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let sender = call.self_object()?;
    let event = Name::new(&call.string(0)?);
    let args = call.arg(1)?.clone();
    let listeners = call
        .world
        .registrations
        .listeners(Registry::Custom, sender.form, &event)
        .to_vec();
    let handler = Handler::custom(&event);
    for listener in listeners {
        let delivery = Delivery {
            event: event.clone(),
            handler: handler.clone(),
            args: vec![call.self_value.clone(), args.clone()],
        };
        call.post(listener, delivery);
    }
    Ok(done())
}

/// `RegisterForCustomEvent(ScriptObject akSender, CustomEventName asEventName)`: this instance
/// gets the event while it stays registered.
fn register_for_custom_event(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (listener, sender, event) = registration(call)?;
    call.world
        .registrations
        .listen(Registry::Custom, sender, &event, listener);
    Ok(done())
}

/// `UnregisterForCustomEvent(ScriptObject akSender, CustomEventName asEventName)`
fn unregister_for_custom_event(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (listener, sender, event) = registration(call)?;
    call.world
        .registrations
        .forget(Registry::Custom, sender, &event, listener);
    Ok(done())
}

/// `UnregisterForAllCustomEvents()`
fn unregister_for_all_custom_events(
    call: &mut NativeCall<'_>,
) -> Result<NativeOutcome, NativeError> {
    forget_all(call, &[Registry::Custom])
}

/// `bool RegisterForRemoteEvent(ScriptObject akEventSource, string asEventName)`: this instance
/// gets the source's event through its handler `::remote_<SourceType>_<Event>` while it stays
/// registered. Events the engine has no source for yet are registered alike and never come.
///
/// ASSUMED: it succeeds for any event name, and returns true for a repeated registration too.
fn register_for_remote_event(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (listener, sender, event) = registration(call)?;
    call.world
        .registrations
        .listen(Registry::Remote, sender, &event, listener);
    Ok(NativeOutcome::Return(Value::Bool(true)))
}

/// `UnregisterForRemoteEvent(ScriptObject akEventSource, string asEventName)`
fn unregister_for_remote_event(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    let (listener, sender, event) = registration(call)?;
    call.world
        .registrations
        .forget(Registry::Remote, sender, &event, listener);
    Ok(done())
}

/// `UnregisterForAllRemoteEvents()`
fn unregister_for_all_remote_events(
    call: &mut NativeCall<'_>,
) -> Result<NativeOutcome, NativeError> {
    forget_all(call, &[Registry::Remote])
}

/// `UnregisterForAllEvents()`: custom and remote events; the other kinds of registration have no
/// implementation that could hold one.
fn unregister_for_all_events(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    forget_all(call, &[Registry::Custom, Registry::Remote])
}

fn forget_all(
    call: &mut NativeCall<'_>,
    registries: &[Registry],
) -> Result<NativeOutcome, NativeError> {
    let listener = call.self_instance()?;
    call.world.registrations.forget_all(registries, listener);
    Ok(done())
}

/// The instance registering, the sender (argument 0, never None) and the event (argument 1).
fn registration(call: &NativeCall<'_>) -> Result<(InstanceId, FormHandle, Name), NativeError> {
    let listener = call.self_instance()?;
    let sender = call.some_object(0)?;
    Ok((listener, sender.form, Name::new(&call.string(1)?)))
}

#[cfg(test)]
mod tests {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::properties::{PropertyInput, parse_properties};
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, func, id, int, none, script, string,
    };
    use crate::papyrus::test_vm::{FunctionExt, Harness, harness, traces, wait};

    const EVENT: &str = "sender_Ping";
    const SENDER: &str = "sender";

    /// `Sender`: its `OnActivate` sends `sender_Ping` with the arguments `["hello"]`, then traces
    /// "sent".
    fn sender() -> ObjectBuilder {
        script("Sender").parent("ObjectReference").function(
            func("OnActivate")
                .local("args", "Var[]")
                .op(Opcode::ArrayCreate, [id("args"), int(1)])
                .op(
                    Opcode::ArraySetElement,
                    [id("args"), int(0), string("hello")],
                )
                .method(
                    "SendCustomEvent",
                    id("self"),
                    "::nonevar",
                    vec![string(EVENT), id("args")],
                )
                .trace(string("sent")),
        )
    }

    /// The custom event handler of `sender_Ping`, as the compiler names and declares it.
    fn handler() -> FunctionBuilder {
        func("::remote_Sender_Ping")
            .param("akSender", "Sender")
            .param("akArgs", "Var[]")
    }

    /// `f` followed by `name(Source, "sender_Ping")`, `Source` being the sender.
    fn with_source(f: FunctionBuilder, name: &str) -> FunctionBuilder {
        f.method(
            name,
            id("self"),
            "::nonevar",
            vec![id("::Source_var"), string(EVENT)],
        )
    }

    fn register(f: FunctionBuilder) -> FunctionBuilder {
        with_source(f, "RegisterForCustomEvent")
    }

    /// `Listener`, whose property `Source` holds the sender.
    fn listener(functions: impl IntoIterator<Item = FunctionBuilder>) -> ObjectBuilder {
        let builder = script("Listener")
            .parent("ObjectReference")
            .variable("::Source_var", "Sender", none())
            .auto_property("Source", "Sender", "::Source_var");
        functions.into_iter().fold(builder, ObjectBuilder::function)
    }

    fn source() -> Vec<PropertyInput> {
        parse_properties(&format!(
            r#"[{{"name": "Source", "type": "object", "value": {{"form_key": "{SENDER}", "alias": -1}}}}]"#
        ))
        .unwrap()
    }

    /// The sender and a `Listener` on each of `listeners`, after their `OnInit` ran.
    fn scene(listener: ObjectBuilder, listeners: &[&str]) -> Harness {
        let mut harness = harness([sender(), listener]);
        harness.attach(SENDER, "Sender");
        for key in listeners {
            harness.attach_with(key, "Listener", &source());
        }
        harness.run();
        harness
    }

    #[test]
    fn every_registrant_runs_its_handler_on_its_own_stack_and_the_sender_does_not_wait() {
        let on_event = wait(handler().trace(id("self")), 1.0).trace(string("after"));
        let mut harness = scene(listener([register(func("OnInit")), on_event]), &["a", "b"]);
        harness.post("OnActivate", SENDER, &[]);

        assert_eq!(
            traces(&harness.run()),
            ["sent", "[Listener <a>]", "[Listener <b>]"]
        );
        assert_eq!(traces(&harness.run_for(1.0, 1000)), ["after", "after"]);
        assert_eq!(harness.vm.stats().errors, 0);
    }

    /// Each handler traces the sender and the first argument, then overwrites that argument.
    #[test]
    fn handlers_get_the_sender_and_share_the_argument_array() {
        let on_event = handler()
            .local("first", "Var")
            .op(Opcode::ArrayGetElement, [id("first"), id("akArgs"), int(0)])
            .trace(id("akSender"))
            .trace(id("first"))
            .op(
                Opcode::ArraySetElement,
                [id("akArgs"), int(0), string("changed")],
            );
        let mut harness = scene(listener([register(func("OnInit")), on_event]), &["a", "b"]);
        harness.post("OnActivate", SENDER, &[]);

        assert_eq!(
            traces(&harness.run()),
            [
                "sent",
                "[Sender <sender>]",
                "hello",
                "[Sender <sender>]",
                "changed"
            ]
        );
    }

    #[test]
    fn an_unregistered_instance_no_longer_gets_the_event() {
        for unregister in [
            with_source(func("OnActivate"), "UnregisterForCustomEvent"),
            func("OnActivate").method(
                "UnregisterForAllCustomEvents",
                id("self"),
                "::nonevar",
                vec![],
            ),
        ] {
            let on_event = handler().trace(id("self"));
            let mut harness = scene(
                listener([register(func("OnInit")), on_event, unregister]),
                &["a"],
            );
            harness.post("OnActivate", "a", &[]);
            harness.run();
            harness.post("OnActivate", SENDER, &[]);

            assert_eq!(traces(&harness.run()), ["sent"]);
        }
    }

    #[test]
    fn a_registrant_still_in_oninit_gets_the_event_once_oninit_has_returned() {
        let on_init = wait(register(func("OnInit")), 1.0).trace(string("init"));
        let mut harness = scene(listener([on_init, handler().trace(id("self"))]), &["a"]);
        harness.post("OnActivate", SENDER, &[]);

        assert_eq!(traces(&harness.run()), ["sent"]);
        assert_eq!(
            traces(&harness.run_for(1.0, 1000)),
            ["init", "[Listener <a>]"]
        );
    }

    #[test]
    fn registering_for_a_none_sender_logs_and_the_script_continues() {
        let on_init = func("OnInit")
            .method(
                "RegisterForCustomEvent",
                id("self"),
                "::nonevar",
                vec![none(), string(EVENT)],
            )
            .trace(string("continued"));
        let mut harness = harness([sender(), listener([on_init])]);
        harness.attach_with("a", "Listener", &source());

        assert_eq!(traces(&harness.run()), ["continued"]);
        assert_eq!(harness.vm.stats().errors, 1);
    }

    #[test]
    fn an_event_without_registrants_goes_nowhere() {
        let mut harness = scene(listener([handler().trace(id("self"))]), &["a"]);
        harness.post("OnActivate", SENDER, &[]);

        assert_eq!(traces(&harness.run()), ["sent"]);
        let stats = harness.vm.stats();
        assert_eq!((stats.errors, stats.stacks_alive), (0, 0));
    }
}
