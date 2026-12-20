//! `OPENFO4_PAPYRUS_TRACE_CALLS`: with the machine's `trace_calls` set, every native call is logged
//! with its caller, and every call of an unbound native as a warning, each time.

use std::sync::{Arc, Mutex};

use tracing::Level;
use tracing_subscriber::layer::SubscriberExt;

use crate::papyrus::test_pex::{func, id, script, string};
use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts};

/// The events logged, as (level, message).
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<(Level, String)>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), message.0));
    }
}

/// Runs a script that makes one bound native call and two calls of an unbound one.
fn run_calls(trace: bool) -> Vec<(Level, String)> {
    let caller = script("T").parent("ObjectReference").function(
        func("OnInit")
            .local("place", "Location")
            .global_call("Debug", "Notification", "::nonevar", vec![string("hi")])
            .method("GetCurrentLocation", id("self"), "place", vec![])
            .method("GetCurrentLocation", id("self"), "place", vec![]),
    );
    let mut harness = Harness::new(Scripts::with_base_types().add(caller));
    harness.vm.machine_mut().trace_calls = trace;
    harness.attach(REF, "T");
    let lines = Lines::default();
    let subscriber = tracing_subscriber::registry().with(lines.clone());
    tracing::subscriber::with_default(subscriber, || {
        harness.run();
    });
    let logged = lines.0.lock().unwrap().clone();
    logged
        .into_iter()
        .filter(|(_, text)| text.starts_with("call "))
        .collect()
}

#[test]
fn with_the_switch_every_native_call_is_logged_and_each_unbound_call_is_a_warning() {
    let lines = run_calls(true);

    let debug: Vec<&str> = lines
        .iter()
        .filter(|(level, _)| *level == Level::DEBUG)
        .map(|(_, text)| text.as_str())
        .collect();
    let warnings: Vec<&str> = lines
        .iter()
        .filter(|(level, _)| *level == Level::WARN)
        .map(|(_, text)| text.as_str())
        .collect();
    assert_eq!(debug.len(), 1, "{lines:?}");
    assert!(debug[0].contains("T.OnInit") && debug[0].contains("-> native Debug.Notification"));
    assert_eq!(
        warnings.len(),
        2,
        "once per call, not once per native: {lines:?}"
    );
    assert!(
        warnings.iter().all(|text| text
            .contains("UNBOUND native ObjectReference.GetCurrentLocation")
            && text.contains("T.OnInit")
            && text.contains(&format!(" on {REF} ->"))),
        "{warnings:?}"
    );
}

#[test]
fn without_the_switch_no_native_call_is_logged() {
    assert_eq!(run_calls(false), []);
}
