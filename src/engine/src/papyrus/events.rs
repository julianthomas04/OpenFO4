//! Events: fan-out to the instances of a form, the `OnInit` gate, timers and state changes.

use super::machine::Machine;
use super::name::Name;
use super::object::{FormHandle, InstanceId, QueuedEvent};
use super::scheduler::{Frame, FrameBody, Stack, StatePhase};
use super::value::Value;

const ON_TIMER: &str = "OnTimer";
const ON_END_STATE: &str = "OnEndState";
const ON_BEGIN_STATE: &str = "OnBeginState";

impl Machine {
    /// Sends an event to every instance attached to the form, in attachment order.
    pub fn post_event(&mut self, form: FormHandle, event: &Name, args: &[Value]) {
        let attached = self.world.forms.get(form).attached.clone();
        for instance in attached {
            self.post_to_instance(instance, event.clone(), args.to_vec());
        }
    }

    /// Sends an event to one instance; it waits while the instance's `OnInit` has not returned.
    pub fn post_to_instance(&mut self, instance: InstanceId, event: Name, args: Vec<Value>) {
        let Some(target) = self.world.instances.get_mut(instance) else {
            return;
        };
        if target.init_stack.is_some() {
            target.deferred.push(QueuedEvent { name: event, args });
            return;
        }
        self.spawn_event(instance, event, args);
    }

    /// Opens the `OnInit` gate and sends the events that waited behind it, in order.
    pub fn complete_init(&mut self, instance: InstanceId) {
        let Some(target) = self.world.instances.get_mut(instance) else {
            return;
        };
        target.init_stack = None;
        for event in std::mem::take(&mut target.deferred) {
            self.spawn_event(instance, event.name, event.args);
        }
    }

    /// Advances every timer by `dt` and sends `OnTimer(aiTimerID)` for those that expired,
    /// earliest expiry first, then in the order they were started.
    pub fn advance_timers(&mut self, dt: f32) {
        let mut expired = Vec::new();
        for (id, instance) in self.world.instances.iter_mut() {
            for timer in &mut instance.timers {
                timer.remaining -= dt;
                if timer.remaining <= 0.0 {
                    expired.push((timer.remaining, timer.sequence, id, timer.id));
                }
            }
            instance.timers.retain(|timer| timer.remaining > 0.0);
        }
        expired.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, _, instance, timer) in expired {
            self.post_to_instance(instance, Name::new(ON_TIMER), vec![Value::Int(timer)]);
        }
    }

    /// One phase of a state change, run by the stack that holds the instance: `OnEndState(new)`
    /// in the old state, the switch, `OnBeginState(old)` in the new state.
    ///
    /// ASSUMED: the handlers run on the calling stack before `GotoState` returns (as the
    /// compiler-generated `GotoState` of earlier games did), and a switch to the current state
    /// still runs both.
    pub fn advance_state_change(&mut self, stack: &mut Stack) {
        let frame = stack.frames.last_mut().expect("a state change frame");
        let FrameBody::StateChange { new_state, phase } = &mut frame.body else {
            return;
        };
        let instance_id = frame.instance.expect("a state change runs in an instance");
        let Some(instance) = self.world.instances.get_mut(instance_id) else {
            Self::return_from_frame(stack, Value::None);
            return;
        };
        let (handler, argument) = match phase {
            StatePhase::Leave => {
                let old_state = instance.state.clone();
                let handler = instance
                    .class
                    .function(&old_state, &Name::new(ON_END_STATE));
                let handler = handler.cloned();
                *phase = StatePhase::Enter { old_state };
                (handler, new_state.clone())
            }
            StatePhase::Enter { old_state } => {
                let old_state = old_state.clone();
                instance.state = new_state.clone();
                let handler = instance
                    .class
                    .function(new_state, &Name::new(ON_BEGIN_STATE))
                    .cloned();
                *phase = StatePhase::Done;
                (handler, old_state)
            }
            StatePhase::Done => {
                Self::return_from_frame(stack, Value::None);
                return;
            }
        };
        let Some(handler) = handler else {
            return;
        };
        let self_value = frame.self_value.clone();
        // Handlers without the state parameter (the shape of earlier games) are called without it.
        let args = match handler.params.len() {
            0 => Vec::new(),
            1 => vec![Value::Str(argument.shared_text())],
            count => {
                let message = format!("{} takes {count} arguments, expected 1", handler.name);
                self.report(stack, &message);
                return;
            }
        };
        stack
            .frames
            .push(Frame::script(handler, Some(instance_id), self_value, args));
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, float, func, id, int, script, string,
    };
    use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, host_form, traces};

    fn harness(builders: impl IntoIterator<Item = ObjectBuilder>) -> Harness {
        let mut scripts = Scripts::with_base_types();
        for builder in builders {
            scripts = scripts.add(builder);
        }
        Harness::new(scripts)
    }

    fn goto_state(f: FunctionBuilder, state: &str) -> FunctionBuilder {
        f.method("GotoState", id("self"), "::nonevar", vec![string(state)])
    }

    fn wait(f: FunctionBuilder, seconds: f32) -> FunctionBuilder {
        f.global_call("Utility", "Wait", "::nonevar", vec![float(seconds)])
    }

    fn start_timer(f: FunctionBuilder, seconds: f32, id: i32) -> FunctionBuilder {
        f.method(
            "StartTimer",
            crate::papyrus::test_pex::id("self"),
            "::nonevar",
            vec![float(seconds), int(id)],
        )
    }

    fn on_timer() -> FunctionBuilder {
        func("OnTimer")
            .param("aiTimerID", "Int")
            .trace(id("aiTimerID"))
    }

    #[test]
    fn an_event_reaches_every_attached_script_in_attachment_order() {
        let first = script("First")
            .parent("ObjectReference")
            .function(func("OnActivate").trace(string("first")));
        let second = script("Second")
            .parent("ObjectReference")
            .function(func("OnActivate").trace(string("second")));
        let mut harness = harness([first, second]);
        harness.attach(REF, "First");
        harness.attach(REF, "Second");
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), ["first", "second"]);
    }

    #[test]
    fn an_event_without_a_handler_is_dropped_silently() {
        let mut harness = harness([script("T")]);
        harness.attach(REF, "T");
        harness.post("OnUnknown", REF, &[]);
        harness.run();

        let stats = harness.vm.stats();
        assert_eq!((stats.errors, stats.stacks_alive), (0, 0));
    }

    #[test]
    fn handlers_are_looked_up_in_the_current_state_then_the_default_state() {
        let builder = script("T")
            .auto_state("Busy")
            .function(func("OnActivate").trace(string("default")))
            .function(func("OnOther").trace(string("fallback")))
            .state("Busy", [func("OnActivate").trace(string("busy"))]);
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.post("OnOther", REF, &[]);

        assert_eq!(traces(&harness.run()), ["busy", "fallback"]);
    }

    #[test]
    fn events_wait_until_oninit_has_returned() {
        let builder = script("T")
            .function(wait(func("OnInit"), 1.0).trace(string("init")))
            .function(func("OnActivate").trace(string("activate")));
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(1.0, 1000)), ["init", "activate"]);
    }

    #[test]
    fn gotostate_runs_onendstate_switches_then_runs_onbeginstate() {
        let builder = script("T")
            .parent("ObjectReference")
            .auto_state("A")
            .local_state_function()
            .function(
                goto_state(func("OnInit"), "B")
                    .trace(string("after"))
                    .local("now", "String")
                    .method("GetState", id("self"), "now", vec![])
                    .trace(id("now")),
            );
        let mut harness = harness([builder]);
        harness.attach(REF, "T");

        assert_eq!(traces(&harness.run()), ["end:B", "begin:A", "after", "B"]);
    }

    #[test]
    fn gotostate_without_state_handlers_just_switches() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(goto_state(func("OnInit"), "Ready"))
            .function(func("OnActivate").trace(string("default")))
            .state("Ready", [func("OnActivate").trace(string("ready"))]);
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), ["ready"]);
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn a_handler_that_enters_a_busy_state_turns_away_events_queued_behind_it() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(goto_state(
                wait(
                    goto_state(func("OnActivate"), "Busy").trace(string("activated")),
                    1.0,
                ),
                "",
            ))
            .state("Busy", [func("OnActivate")]);
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), ["activated"]);
        assert_eq!(traces(&harness.run_for(1.0, 1000)), Vec::<String>::new());
        harness.post("OnActivate", REF, &[]);
        assert_eq!(traces(&harness.run()), ["activated"]);
    }

    #[test]
    fn a_timer_fires_ontimer_once_its_interval_has_passed() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(start_timer(func("OnInit"), 1.0, 7))
            .function(on_timer());
        let mut harness = harness([builder]);
        harness.attach(REF, "T");

        assert_eq!(traces(&harness.run()), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(0.5, 1000)), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(0.5, 1000)), ["7"]);
        assert_eq!(traces(&harness.run_for(5.0, 1000)), Vec::<String>::new());
    }

    #[test]
    fn restarting_a_timer_replaces_the_running_one() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(start_timer(func("OnInit"), 1.0, 7))
            .function(start_timer(func("OnActivate"), 1.0, 7))
            .function(on_timer());
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();
        harness.run_for(0.5, 1000);
        harness.post("OnActivate", REF, &[]);
        harness.run();

        assert_eq!(traces(&harness.run_for(0.6, 1000)), Vec::<String>::new());
        assert_eq!(traces(&harness.run_for(0.4, 1000)), ["7"]);
        assert_eq!(traces(&harness.run_for(5.0, 1000)), Vec::<String>::new());
    }

    #[test]
    fn a_cancelled_timer_never_fires() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(start_timer(func("OnInit"), 1.0, 7).method(
                "CancelTimer",
                id("self"),
                "::nonevar",
                vec![int(7)],
            ))
            .function(on_timer());
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();

        assert_eq!(traces(&harness.run_for(2.0, 1000)), Vec::<String>::new());
    }

    #[test]
    fn timers_expiring_in_one_run_fire_earliest_first() {
        let builder = script("T")
            .parent("ObjectReference")
            .function(start_timer(start_timer(func("OnInit"), 2.0, 1), 1.0, 2))
            .function(on_timer());
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();

        assert_eq!(traces(&harness.run_for(3.0, 1000)), ["2", "1"]);
    }

    #[test]
    fn an_event_passes_its_arguments_to_the_handler() {
        let builder = script("T").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .trace(id("akActionRef")),
        );
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        let player = harness.vm.form_value(&host_form("player", "Actor"));
        harness.post("OnActivate", REF, &[player]);

        assert_eq!(traces(&harness.run()), ["[Actor <player>]"]);
    }

    #[test]
    fn an_event_with_the_wrong_argument_count_is_logged_and_dropped() {
        let builder = script("T").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .trace(string("ran")),
        );
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);

        assert_eq!(traces(&harness.run()), Vec::<String>::new());
        assert_eq!(harness.vm.stats().errors, 1);
    }

    trait StateHandlers {
        fn local_state_function(self) -> Self;
    }

    impl StateHandlers for ObjectBuilder {
        /// `OnEndState` in state `A` and `OnBeginState` in state `B`, each tracing its argument.
        fn local_state_function(self) -> Self {
            let handler = |name: &str, param: &str, prefix: &str| {
                func(name)
                    .param(param, "String")
                    .local("line", "String")
                    .op(Opcode::StrCat, [id("line"), string(prefix), id(param)])
                    .trace(id("line"))
            };
            self.state("A", [handler("OnEndState", "asNewState", "end:")])
                .state("B", [handler("OnBeginState", "asOldState", "begin:")])
        }
    }
}
