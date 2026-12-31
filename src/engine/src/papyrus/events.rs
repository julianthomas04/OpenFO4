//! Events: fan-out to the instances of a form and to the scripts listening to it, the `OnInit`
//! gate and timers.

use std::cmp::Reverse;
use std::rc::Rc;

use super::machine::Machine;
use super::name::Name;
use super::object::{FormHandle, InstanceId};
use super::registrations::Registry;
use super::scheduler::Origin;
use super::value::{ObjectValue, Value};

const ON_TIMER: &str = "OnTimer";
const ON_ANIMATION_EVENT: &str = "OnAnimationEvent";

/// An animation event name as every comparison takes it: without the blanks around it. A marker the
/// model spells with one still matches the name a script registers or waits for.
pub fn animation_event_name(name: &str) -> &str {
    name.trim()
}

/// Whether two animation event names are the same event: equal once normalised, whatever the case.
pub fn same_animation_event(a: &str, b: &str) -> bool {
    animation_event_name(a).eq_ignore_ascii_case(animation_event_name(b))
}

/// The prefix the compiler gives the functions that handle another object's events.
const LISTENER_PREFIX: &str = "::remote_";

/// Which function of an instance takes an event.
#[derive(Clone)]
pub(crate) enum Handler {
    /// The function named as the event: an event of the instance's own form.
    Own,
    /// `::remote_<event>`, for a custom event the instance registered for; the event name is
    /// already `<sending script>_<Event>`.
    Custom(Name),
    /// The first of `::remote_<SenderType>_<Event>` the instance has in its state, for an event
    /// of another form the instance registered for; the most derived sender type comes first.
    Remote(Rc<[Name]>),
}

/// An event on its way to one instance.
pub(crate) struct Delivery {
    pub event: Name,
    pub handler: Handler,
    /// For a listener's handler the sender comes first; it is cast to the handler's first
    /// parameter when the handler is chosen.
    pub args: Vec<Value>,
    /// The stack it starts belongs to the game start (see `Machine::in_start_set`).
    pub start: bool,
}

impl Delivery {
    pub fn own(event: Name, args: Vec<Value>) -> Self {
        Self {
            event,
            handler: Handler::Own,
            args,
            start: false,
        }
    }
}

impl Handler {
    /// The custom event handler of `event`, as the compiler names it.
    pub fn custom(event: &Name) -> Self {
        Self::Custom(Name::new(&format!("{LISTENER_PREFIX}{event}")))
    }

    /// The names the handler may have, the one to try first first.
    pub fn names<'a>(&'a self, event: &'a Name) -> &'a [Name] {
        match self {
            Self::Own => std::slice::from_ref(event),
            Self::Custom(name) => std::slice::from_ref(name),
            Self::Remote(names) => names,
        }
    }

    pub fn is_listener(&self) -> bool {
        !matches!(self, Self::Own)
    }
}

impl Machine {
    /// Sends an event to every instance attached to the form, in attachment order, then to every
    /// instance registered for it as a remote event, with the form prepended to the arguments.
    ///
    /// ASSUMED: the form's own scripts get the event before the registrants, and registrants get
    /// it in the order they registered.
    pub fn post_event(&mut self, form: FormHandle, event: &Name, args: &[Value], origin: Origin) {
        let start = origin.is_game_start();
        let attached = self.world.forms.get(form).attached.clone();
        for instance in attached {
            let delivery = Delivery {
                start,
                ..Delivery::own(event.clone(), args.to_vec())
            };
            self.post_to_instance(instance, delivery);
        }
        let listeners = self
            .world
            .registrations
            .listeners(Registry::Remote, form, event)
            .to_vec();
        if listeners.is_empty() {
            return;
        }
        let handler = Handler::Remote(self.remote_handler_names(form, event));
        let sender = Value::Object(ObjectValue {
            form,
            instance: None,
        });
        let with_sender: Vec<Value> = std::iter::once(sender)
            .chain(args.iter().cloned())
            .collect();
        for listener in listeners {
            let delivery = Delivery {
                event: event.clone(),
                handler: handler.clone(),
                args: with_sender.clone(),
                start,
            };
            self.post_to_instance(listener, delivery);
        }
    }

    /// Sends `OnAnimationEvent(sender, name)` to the instances registered for the animation event
    /// `name` of the reference, in the order they registered, and to nobody else: the
    /// reference's own scripts hear it only when they registered.
    pub fn post_animation_event(&mut self, sender: FormHandle, name: &str) {
        let listeners = self
            .world
            .registrations
            .listeners(
                Registry::Animation,
                sender,
                &Name::new(animation_event_name(name)),
            )
            .to_vec();
        if !listeners.is_empty() {
            tracing::info!(
                target: super::LOG_TARGET,
                "animation event '{name}' of {}: {} registered instance(s) notified",
                self.world.forms.get(sender).identity.key,
                listeners.len()
            );
        }
        let args = vec![
            Value::Object(ObjectValue {
                form: sender,
                instance: None,
            }),
            Value::Str(name.into()),
        ];
        for listener in listeners {
            self.post_to_instance(
                listener,
                Delivery::own(Name::new(ON_ANIMATION_EVENT), args.clone()),
            );
        }
    }

    /// `::remote_<Type>_<event>` for every type the sender is, each type once, the deepest in the
    /// inheritance first; types of equal depth keep the order of the chains of its attached
    /// scripts in attachment order, then of its known type.
    ///
    /// ASSUMED: when a listener has handlers for several of these types, the most derived type
    /// wins. In the installed scripts one script (`FollowersScript`) has two for one event, for
    /// `Actor` and `ReferenceAlias`, which no sender is both of.
    fn remote_handler_names(&mut self, sender: FormHandle, event: &Name) -> Rc<[Name]> {
        let form = self.world.forms.get(sender);
        let known_type = form.known_type().cloned();
        let mut classes: Vec<_> = form
            .attached
            .iter()
            .filter_map(|&id| self.world.instances.get(id))
            .map(|instance| Rc::clone(&instance.class))
            .collect();
        if let Some(class) = known_type.and_then(|known| self.library.class(&known).ok()) {
            classes.push(class);
        }
        let mut types: Vec<(usize, &Name)> = Vec::new();
        for class in classes.iter().flat_map(|class| class.chain()) {
            if !types.iter().any(|&(_, name)| name == &class.name) {
                types.push((class.chain().count(), &class.name));
            }
        }
        types.sort_by_key(|&(depth, _)| Reverse(depth));
        types
            .into_iter()
            .map(|(_, ty)| Name::new(&format!("{LISTENER_PREFIX}{ty}_{event}")))
            .collect()
    }

    /// Sends an event to one instance; it waits while the instance's `OnInit` has not returned.
    pub fn post_to_instance(&mut self, instance: InstanceId, delivery: Delivery) {
        let Some(target) = self.world.instances.get_mut(instance) else {
            return;
        };
        if target.init_stack.is_some() {
            target.deferred.push(delivery);
            return;
        }
        self.spawn_event(instance, delivery);
    }

    /// Opens the `OnInit` gate and sends the events that waited behind it, in order.
    pub fn complete_init(&mut self, instance: InstanceId) {
        let Some(target) = self.world.instances.get_mut(instance) else {
            return;
        };
        target.init_stack = None;
        for delivery in std::mem::take(&mut target.deferred) {
            self.spawn_event(instance, delivery);
        }
    }

    /// Advances every timer by `dt` and sends `OnTimer(aiTimerID)` for those that expired,
    /// earliest expiry first, then in the order they were started. While a clock scope is set no
    /// timer advances or expires, one of zero seconds included: an expiry is the engine's clock
    /// raising an event.
    pub fn advance_timers(&mut self, dt: f32) {
        if self.clock_scope.is_some() {
            return;
        }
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
            self.post_to_instance(
                instance,
                Delivery::own(Name::new(ON_TIMER), vec![Value::Int(timer)]),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, float, func, id, int, script, string,
    };
    use crate::papyrus::test_vm::{FunctionExt, REF, harness, host_form, traces, wait};

    fn goto_state(f: FunctionBuilder, state: &str) -> FunctionBuilder {
        f.method("GotoState", id("self"), "::nonevar", vec![string(state)])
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
    fn a_form_without_a_script_is_in_the_default_state_and_cannot_change_it() {
        let builder = script("T").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("state", "String")
                .method("GetState", id("akActionRef"), "state", vec![])
                .op(Opcode::StrCat, [id("state"), string("state:"), id("state")])
                .trace(id("state"))
                .method(
                    "GotoState",
                    id("akActionRef"),
                    "::nonevar",
                    vec![string("Busy")],
                )
                .method("GetState", id("akActionRef"), "state", vec![])
                .op(Opcode::StrCat, [id("state"), string("state:"), id("state")])
                .trace(id("state")),
        );
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.run();
        let npc = harness.vm.form_value(&host_form("npc", "Actor"));
        harness.post("OnActivate", REF, &[npc]);

        assert_eq!(traces(&harness.run()), ["state:", "state:"]);
        assert_eq!(harness.vm.stats().errors, 1);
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
        assert_eq!(
            harness.vm.stats().errors_by_kind,
            [("Event _ passes N arguments, its handler takes N", 1)]
        );
    }

    #[test]
    fn an_event_whose_handler_is_native_is_logged_and_dropped() {
        let builder = script("T").function(func("OnActivate").native());
        let mut harness = harness([builder]);
        harness.attach(REF, "T");
        harness.post("OnActivate", REF, &[]);
        harness.run();

        assert_eq!(
            harness.vm.stats().errors_by_kind,
            [("The handler of event _ is native", 1)]
        );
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

#[cfg(test)]
mod remote_tests {
    use crate::papyrus::properties::{PropertyInput, parse_properties};
    use crate::papyrus::test_pex::{
        FunctionBuilder, ObjectBuilder, func, id, none, script, string,
    };
    use crate::papyrus::test_vm::{FunctionExt, Harness, harness, host_form, identity, traces};
    use crate::papyrus::vm::ListenChange;

    const DOOR: &str = "door";

    /// `Watcher`, whose property `Target` holds the door; its `OnInit` registers for the door's
    /// `OnActivate` and traces what the registration returned.
    fn watcher(functions: impl IntoIterator<Item = FunctionBuilder>) -> ObjectBuilder {
        let on_init = func("OnInit")
            .local("ok", "Bool")
            .method(
                "RegisterForRemoteEvent",
                id("self"),
                "ok",
                vec![id("::Target_var"), string("OnActivate")],
            )
            .trace(id("ok"));
        let builder = script("Watcher")
            .parent("ObjectReference")
            .variable("::Target_var", "ObjectReference", none())
            .auto_property("Target", "ObjectReference", "::Target_var")
            .function(on_init);
        functions.into_iter().fold(builder, ObjectBuilder::function)
    }

    /// The handler of the door's `OnActivate` for a sender seen as `ty`, tracing its arguments.
    fn handler(ty: &str) -> FunctionBuilder {
        func(&format!("::remote_{ty}_OnActivate"))
            .param("akSender", ty)
            .param("akActionRef", "ObjectReference")
            .trace(string(ty))
            .trace(id("akSender"))
            .trace(id("akActionRef"))
    }

    fn target() -> Vec<PropertyInput> {
        parse_properties(&format!(
            r#"[{{"name": "Target", "type": "object", "value": {{"form_key": "{DOOR}", "alias": -1}}}}]"#
        ))
        .unwrap()
    }

    /// The door (an `ObjectReference` without scripts) and a `Watcher` on each of `watchers`,
    /// after their `OnInit` ran and the listen changes so far were taken.
    fn scene(scripts: impl IntoIterator<Item = ObjectBuilder>, watchers: &[&str]) -> Harness {
        let mut harness = harness(scripts);
        harness
            .vm
            .register_form(&host_form(DOOR, "ObjectReference"));
        for key in watchers {
            harness.attach_with(key, "Watcher", &target());
        }
        assert_eq!(traces(&harness.run()), vec!["True"; watchers.len()]);
        harness.vm.take_listen_changes();
        harness
    }

    fn activate_door(harness: &mut Harness) -> Vec<String> {
        let player = harness.vm.form_value(&host_form("player", "Actor"));
        harness.post("OnActivate", DOOR, &[player]);
        traces(&harness.run())
    }

    fn door_change(listened: bool) -> ListenChange {
        ListenChange {
            form: identity(DOOR),
            event: "OnActivate".into(),
            listened,
        }
    }

    #[test]
    fn a_form_without_scripts_reaches_its_registrants_with_itself_prepended() {
        let mut harness = harness([watcher([handler("ObjectReference")])]);
        harness
            .vm
            .register_form(&host_form(DOOR, "ObjectReference"));
        harness.attach_with("w", "Watcher", &target());
        harness.run();

        assert_eq!(harness.vm.take_listen_changes(), [door_change(true)]);
        assert_eq!(
            activate_door(&mut harness),
            [
                "ObjectReference",
                "[ObjectReference <door>]",
                "[Actor <player>]"
            ]
        );
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn the_forms_own_scripts_get_the_event_before_the_registrants_in_registration_order() {
        let own = script("Door").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .trace(string("own")),
        );
        let named = watcher([func("::remote_ObjectReference_OnActivate")
            .param("akSender", "ObjectReference")
            .param("akActionRef", "ObjectReference")
            .trace(id("self"))]);
        let mut harness = harness([own, named]);
        harness.attach(DOOR, "Door");
        for key in ["w2", "w1"] {
            harness.attach_with(key, "Watcher", &target());
        }
        harness.run();

        assert_eq!(
            activate_door(&mut harness),
            ["own", "[Watcher <w2>]", "[Watcher <w1>]"]
        );
    }

    #[test]
    fn the_handler_of_the_most_derived_sender_type_is_chosen() {
        let mut harness = scene(
            [watcher([handler("ObjectReference"), handler("Actor")])],
            &["w"],
        );
        harness.vm.register_form(&host_form(DOOR, "Actor"));

        assert_eq!(
            activate_door(&mut harness),
            ["Actor", "[Actor <door>]", "[Actor <player>]"]
        );
    }

    #[test]
    fn an_unregistered_instance_no_longer_gets_the_event() {
        let unregisters = [
            func("OnLoad").method(
                "UnregisterForRemoteEvent",
                id("self"),
                "::nonevar",
                vec![id("::Target_var"), string("OnActivate")],
            ),
            func("OnLoad").method(
                "UnregisterForAllRemoteEvents",
                id("self"),
                "::nonevar",
                vec![],
            ),
            func("OnLoad").method("UnregisterForAllEvents", id("self"), "::nonevar", vec![]),
        ];
        for unregister in unregisters {
            let mut harness = scene([watcher([handler("ObjectReference"), unregister])], &["w"]);
            harness.post("OnLoad", "w", &[]);
            harness.run();

            assert_eq!(harness.vm.take_listen_changes(), [door_change(false)]);
            assert_eq!(activate_door(&mut harness), Vec::<String>::new());
        }
    }

    #[test]
    fn a_detached_instance_loses_its_registrations() {
        let mut harness = scene([watcher([handler("ObjectReference")])], &["w"]);

        harness.vm.detach(&identity("w"));

        assert_eq!(harness.vm.take_listen_changes(), [door_change(false)]);
        assert_eq!(activate_door(&mut harness), Vec::<String>::new());
        assert_eq!(harness.vm.stats().errors, 0);
    }

    #[test]
    fn a_handler_of_one_state_takes_the_event_only_in_that_state() {
        let arm =
            func("OnLoad").method("GotoState", id("self"), "::nonevar", vec![string("Armed")]);
        let builder = watcher([arm]).state("Armed", [handler("ObjectReference")]);
        let mut harness = scene([builder], &["w"]);

        assert_eq!(activate_door(&mut harness), Vec::<String>::new());
        harness.post("OnLoad", "w", &[]);
        harness.run();
        assert_eq!(
            activate_door(&mut harness),
            [
                "ObjectReference",
                "[ObjectReference <door>]",
                "[Actor <player>]"
            ]
        );
    }

    #[test]
    fn registering_for_a_none_sender_returns_false_logs_and_the_script_continues() {
        let builder = script("Watcher").parent("ObjectReference").function(
            func("OnInit")
                .local("ok", "Bool")
                .method(
                    "RegisterForRemoteEvent",
                    id("self"),
                    "ok",
                    vec![none(), string("OnActivate")],
                )
                .trace(id("ok")),
        );
        let mut harness = harness([builder]);
        harness.attach("w", "Watcher");

        assert_eq!(traces(&harness.run()), ["False"]);
        assert_eq!(harness.vm.stats().errors, 1);
        assert_eq!(harness.vm.take_listen_changes(), []);
    }
}
