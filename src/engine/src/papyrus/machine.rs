//! The state of the virtual machine and its lifecycle operations: attaching and detaching script
//! instances, error reporting and the object model casts consult.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::random::RandomSource;

use super::events::Delivery;
use super::library::{Library, LoadError};
use super::name::Name;
use super::native_arg_trace::NativeArgTrace;
use super::natives::NativeTable;
use super::object::{FormHandle, Instance, InstanceId, World};
use super::properties::{self, PropertyInput};
use super::registrations::Registry;
use super::scheduler::{LatentToken, Stack, StackId};
use super::value::{DescribeObject, ObjectModel, ObjectValue, Value};

const ON_INIT: &str = "OnInit";

pub(crate) struct Machine {
    pub library: Library,
    pub natives: NativeTable,
    pub world: World,
    pub stacks: BTreeMap<StackId, Stack>,
    pub ready: VecDeque<StackId>,
    pub next_stack: u64,
    pub next_latent: u64,
    /// The host latent calls whose waiting stack ended before the host completed them, since the
    /// last `ScriptVm::take_ended_latents`.
    pub ended_latents: Vec<LatentToken>,
    /// The forms whose stacks, and the stacks those spawn by script means, keep the clock; every
    /// other sleeper and every timer stands still. `None`: the clock runs for everything.
    pub clock_scope: Option<HashSet<FormHandle>>,
    /// The stacks that ended, whatever way, since the last `ScriptVm::take_finished_stacks`.
    pub finished: Vec<StackId>,
    /// Whether every native call is logged (`OPENFO4_PAPYRUS_TRACE_CALLS`, read when the machine
    /// is built); see `Machine::trace_native_call`.
    pub trace_calls: bool,
    /// The natives whose arguments are logged (`natives` of `OPENFO4_DIAG`, read when the machine
    /// is built); see `Machine::call_native`.
    pub arg_trace: Option<NativeArgTrace>,
    pub random: Box<dyn RandomSource>,
    pub diagnostics: Diagnostics,
}

/// Distinct errors the machine remembers having logged. Messages carry numbers (indices,
/// lengths), so the set needs a bound; errors first seen past it are counted, not logged.
const MAX_LOGGED_ERRORS: usize = 4096;

/// What went wrong in a script error; errors are counted by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ErrorKind {
    CallOnNone,
    NoSuchFunction,
    NoSuchParentFunction,
    NoSuchGlobalFunction,
    WrongArgumentCount,
    ArgumentTypeMismatch,
    NativeFailed,
    PropertyOnNone,
    NoSuchProperty,
    PropertyNotReadable,
    PropertyReadOnly,
    ElementOfNoneArray,
    IndexOutOfRange,
    NotAnArray,
    ArrayCreateLength,
    ArrayCountInvalid,
    ArrayFull,
    StringTooLong,
    NotAStruct,
    NoSuchStructType,
    NoSuchStructMember,
    MemberOfNoneStruct,
    DivideByZero,
    StateWithoutScript,
    StackEnded,
    NativeEventHandler,
    EventArgumentCount,
}

impl ErrorKind {
    /// Every kind, in declaration order, so `kind as usize` indexes it.
    pub(crate) const ALL: [Self; 27] = [
        Self::CallOnNone,
        Self::NoSuchFunction,
        Self::NoSuchParentFunction,
        Self::NoSuchGlobalFunction,
        Self::WrongArgumentCount,
        Self::ArgumentTypeMismatch,
        Self::NativeFailed,
        Self::PropertyOnNone,
        Self::NoSuchProperty,
        Self::PropertyNotReadable,
        Self::PropertyReadOnly,
        Self::ElementOfNoneArray,
        Self::IndexOutOfRange,
        Self::NotAnArray,
        Self::ArrayCreateLength,
        Self::ArrayCountInvalid,
        Self::ArrayFull,
        Self::StringTooLong,
        Self::NotAStruct,
        Self::NoSuchStructType,
        Self::NoSuchStructMember,
        Self::MemberOfNoneStruct,
        Self::DivideByZero,
        Self::StateWithoutScript,
        Self::StackEnded,
        Self::NativeEventHandler,
        Self::EventArgumentCount,
    ];

    /// The kind in words, as the game's log words such errors where it has one.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::CallOnNone => "Cannot call _() on a None object, aborting function call",
            Self::NoSuchFunction => "Unable to call _ - the object has no such function",
            Self::NoSuchParentFunction => "Unable to call parent function _ - it does not exist",
            Self::NoSuchGlobalFunction => "Unable to call _._ - the function does not exist",
            Self::WrongArgumentCount => "Incorrect number of arguments passed",
            Self::ArgumentTypeMismatch => "An argument could not be cast to the parameter type",
            Self::NativeFailed => "A native function failed",
            Self::PropertyOnNone => "Cannot access property _ on a None object",
            Self::NoSuchProperty => "The object has no property _",
            Self::PropertyNotReadable => "Property _ cannot be read",
            Self::PropertyReadOnly => "Property _ is read-only",
            Self::ElementOfNoneArray => "Cannot access an element of a None array",
            Self::IndexOutOfRange => "Array index N is out of range for N elements",
            Self::NotAnArray => "array_create writes to a variable that is not an array",
            Self::ArrayCreateLength => "Cannot create an array of N elements, the limit is N",
            Self::ArrayCountInvalid => "Cannot add or remove N elements of an array",
            Self::ArrayFull => "Cannot grow an array beyond N elements",
            Self::StringTooLong => "Cannot build a string longer than the limit",
            Self::NotAStruct => "struct_create writes to a variable that is not a struct",
            Self::NoSuchStructType => "The struct type _ does not exist",
            Self::NoSuchStructMember => "The struct has no member _",
            Self::MemberOfNoneStruct => "Cannot access member _ of a None struct",
            Self::DivideByZero => "Divide by zero",
            Self::StateWithoutScript => "Cannot change the state of a form without a script",
            Self::StackEnded => "The stack was ended",
            Self::NativeEventHandler => "The handler of event _ is native",
            Self::EventArgumentCount => "Event _ passes N arguments, its handler takes N",
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Diagnostics {
    /// Every script error, logged or not.
    pub errors: u64,
    pub instructions: u64,
    /// The most frames a stack has held, to check [`super::exec`]'s call depth limit against.
    pub deepest_stack: usize,
    /// Calls of native functions without an implementation, by script and function.
    pub unbound_natives: HashMap<(Name, Name), u64>,
    /// The errors logged so far by script, function and message; each is logged once.
    logged_errors: HashSet<(Name, Name, String)>,
    /// The script properties whose alias values were dropped, by script and property; each is
    /// logged once, at debug level (the host summarizes them per cell).
    dropped_aliases: HashSet<(Name, Name)>,
    /// Every error by kind, indexed by `kind as usize`.
    pub by_kind: [u64; ErrorKind::ALL.len()],
    /// Every error by script, function and kind, counted where it happens (the log holds only
    /// the first of each), for the tests that break the game's script errors down.
    #[cfg(test)]
    pub occurrences: HashMap<(Name, Name, ErrorKind), u64>,
    /// Calls of implemented natives that did not fail, by script and function.
    #[cfg(test)]
    pub bound_natives: HashMap<(Name, Name), u64>,
    /// Handlers of custom and of remote events that started.
    #[cfg(test)]
    pub listener_handlers: ListenerHandlers,
}

#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct ListenerHandlers {
    pub custom: u64,
    pub remote: u64,
}

impl Diagnostics {
    /// Counts an error; `true` when it is the first of its script, function and message, which
    /// is the one to log.
    fn count_error(
        &mut self,
        script: &Name,
        function: &Name,
        kind: ErrorKind,
        message: &str,
    ) -> bool {
        self.errors += 1;
        self.by_kind[kind as usize] += 1;
        #[cfg(test)]
        {
            *self
                .occurrences
                .entry((script.clone(), function.clone(), kind))
                .or_insert(0) += 1;
        }
        let key = (script.clone(), function.clone(), message.to_owned());
        if self.logged_errors.contains(&key) {
            return false;
        }
        match self.logged_errors.len() {
            remembered if remembered < MAX_LOGGED_ERRORS => {
                self.logged_errors.insert(key);
                true
            }
            MAX_LOGGED_ERRORS => {
                self.logged_errors.insert(key);
                tracing::warn!(
                    target: super::LOG_TARGET,
                    "papyrus: {MAX_LOGGED_ERRORS} distinct script errors logged, further ones are only counted"
                );
                false
            }
            _ => false,
        }
    }

    /// The errors of each kind that happened, by label, in declaration order.
    pub fn errors_by_kind(&self) -> Vec<(&'static str, u64)> {
        ErrorKind::ALL
            .iter()
            .zip(self.by_kind)
            .filter(|(_, count)| *count > 0)
            .map(|(kind, count)| (kind.label(), count))
            .collect()
    }

    /// The unbound native calls by `Script.Function`.
    pub fn unbound_natives_by_name(&self) -> BTreeMap<String, u64> {
        self.unbound_natives
            .iter()
            .map(|((script, function), count)| (format!("{script}.{function}"), *count))
            .collect()
    }
}

/// Casts and string conversion of objects: the forms and instances, plus the classes of types.
pub(crate) struct ObjectContext<'a> {
    pub library: &'a mut Library,
    pub world: &'a World,
}

impl Machine {
    pub fn new(library: Library, natives: NativeTable, random: Box<dyn RandomSource>) -> Self {
        Self {
            library,
            natives,
            world: World::default(),
            stacks: BTreeMap::new(),
            ready: VecDeque::new(),
            next_stack: 0,
            next_latent: 0,
            ended_latents: Vec::new(),
            clock_scope: None,
            finished: Vec::new(),
            trace_calls: crate::utils::env_flag("OPENFO4_PAPYRUS_TRACE_CALLS", false),
            arg_trace: NativeArgTrace::from_config(&crate::diag::config()),
            random,
            diagnostics: Diagnostics::default(),
        }
    }

    /// Creates an instance of `script` on `form` with its variable defaults and property values
    /// and queues its `OnInit`. Events for the instance wait until `OnInit` has returned.
    ///
    /// ASSUMED: the instance starts in its auto state without an `OnBeginState` call.
    pub fn attach(
        &mut self,
        form: FormHandle,
        script: &Name,
        properties: &[PropertyInput],
    ) -> Result<InstanceId, LoadError> {
        let class = self.library.class(script)?;
        let instance = Instance {
            variables: class.variables.iter().map(|v| v.initial.clone()).collect(),
            state: class.auto_state.clone(),
            class,
            form,
            lock_owner: None,
            lock_waiters: VecDeque::new(),
            init_stack: None,
            deferred: Vec::new(),
            timers: Vec::new(),
        };
        let id = self.world.instances.insert(instance);
        self.apply_properties(id, properties);
        self.world.forms.get_mut(form).attached.push(id);
        let init = self.spawn_event(id, Delivery::own(Name::new(ON_INIT), Vec::new()));
        self.stacks.get_mut(&init).expect("just spawned").init_of = Some(id);
        self.world
            .instances
            .get_mut(id)
            .expect("just inserted")
            .init_stack = Some(init);
        Ok(id)
    }

    /// Removes every instance attached to `form`.
    ///
    /// ASSUMED: every stack with a frame in a removed instance ends, and its queued events are
    /// dropped; the object is gone, so nothing can continue in it. Its registrations for other
    /// objects' events go with it.
    ///
    /// ASSUMED behaviour of the original: the custom-event registrations whose sender is the
    /// form go too, so a script attached to the form later is another sender for them; remote
    /// registrations of other objects' events are kept.
    pub fn detach(&mut self, form: FormHandle) {
        self.world
            .registrations
            .forget_sender(Registry::Custom, form);
        let attached = std::mem::take(&mut self.world.forms.get_mut(form).attached);
        for instance in attached {
            self.world
                .registrations
                .forget_all(&Registry::ALL, instance);
            let victims = self.stacks_in(instance);
            for victim in victims {
                self.kill(victim);
            }
            self.world.instances.remove(instance);
        }
        self.release_unreferenced_layers();
    }

    /// The stacks with a frame in the instance, or that start in it.
    fn stacks_in(&self, instance: InstanceId) -> Vec<StackId> {
        self.stacks
            .values()
            .filter(|stack| stack.instances().any(|found| found == instance))
            .map(|stack| stack.id)
            .collect()
    }

    /// Whether a stack runs or waits in an instance attached to `form`, or an event waits for the
    /// end of an instance's `OnInit`.
    pub fn is_busy(&self, form: FormHandle) -> bool {
        self.world.forms.get(form).attached.iter().any(|&instance| {
            !self.stacks_in(instance).is_empty()
                || self
                    .world
                    .instances
                    .get(instance)
                    .is_some_and(|found| !found.deferred.is_empty())
        })
    }

    /// What keeps `form` busy, a line per stack and per instance whose events wait for its
    /// `OnInit`: the script, the stack's state, and whether the stack keeps the clock by its mark,
    /// by its instance, or not at all.
    pub fn describe_busy(&self, form: FormHandle) -> Vec<String> {
        let mut lines = Vec::new();
        for &instance in &self.world.forms.get(form).attached {
            let Some(found) = self.world.instances.get(instance) else {
                continue;
            };
            let script = &found.class.name;
            for id in self.stacks_in(instance) {
                let stack = &self.stacks[&id];
                let clock = if stack.start {
                    "in the start set by its mark"
                } else if self.in_start_set(stack) {
                    "in the start set by its instance"
                } else {
                    "outside the start set"
                };
                lines.push(format!("{script}: {}, {clock}", stack.state.describe()));
            }
            if !found.deferred.is_empty() {
                lines.push(format!(
                    "{script}: {} events wait for its OnInit",
                    found.deferred.len()
                ));
            }
        }
        lines
    }

    /// How many timers are started and not expired.
    pub fn timer_count(&self) -> usize {
        self.world
            .instances
            .values()
            .map(|instance| instance.timers.len())
            .sum()
    }

    /// Whether a script attached to `form` has a handler for `event` in its current state.
    pub fn handles_event(&self, form: FormHandle, event: &Name) -> bool {
        self.world.forms.get(form).attached.iter().any(|&instance| {
            self.world
                .instances
                .get(instance)
                .is_some_and(|found| found.class.function(&found.state, event).is_some())
        })
    }

    pub fn instance_object(&self, instance: InstanceId) -> Value {
        self.world
            .instances
            .get(instance)
            .map_or(Value::None, |found| {
                Value::Object(ObjectValue {
                    form: found.form,
                    instance: Some(instance),
                })
            })
    }

    pub fn objects(&mut self) -> ObjectContext<'_> {
        ObjectContext {
            library: &mut self.library,
            world: &self.world,
        }
    }

    /// Counts an error that happened where no script stack runs, a call made by the host.
    pub fn report_unlocated(&mut self, kind: ErrorKind, message: &str) {
        let nowhere = Name::new("");
        if self
            .diagnostics
            .count_error(&nowhere, &nowhere, kind, message)
        {
            tracing::error!(target: super::LOG_TARGET, "papyrus: {message}");
        }
    }

    /// Counts a script error and logs it with where the stack is, once per script, function and
    /// message: a script repeating an error in a loop or on every event would flood the log.
    pub fn report(&mut self, stack: &Stack, kind: ErrorKind, message: &str) {
        let Some(frame) = stack.frames.last() else {
            self.report_unlocated(kind, message);
            return;
        };
        let function = &frame.function;
        if !self
            .diagnostics
            .count_error(&function.script, &function.name, kind, message)
        {
            return;
        }
        let state = frame
            .instance
            .and_then(|id| self.world.instances.get(id))
            .map_or_else(|| function.state.to_string(), |i| i.state.to_string());
        let instruction = frame.pc.saturating_sub(1);
        tracing::error!(
            target: super::LOG_TARGET,
            script = %function.script,
            state = %state,
            function = %function.name,
            instruction,
            line = ?function.line(instruction),
            "papyrus: {message}"
        );
    }

    /// How many distinct errors have been logged, each once.
    #[cfg(test)]
    pub fn logged_error_count(&self) -> usize {
        self.diagnostics.logged_errors.len()
    }

    /// Counts a call of a native without an implementation and warns on the first one.
    pub fn record_unbound(&mut self, script: &Name, function: &Name) {
        let count = self
            .diagnostics
            .unbound_natives
            .entry((script.clone(), function.clone()))
            .or_insert(0);
        if *count == 0 {
            tracing::warn!(target: super::LOG_TARGET, "papyrus: the native function {script}.{function} is not implemented");
        }
        *count += 1;
    }

    /// ASSUMED: attached values fill auto properties directly, without running setters; a value
    /// for a property with accessors is ignored with a warning, as is one for an unknown property.
    fn apply_properties(&mut self, instance: InstanceId, inputs: &[PropertyInput]) {
        let class = Rc::clone(
            &self
                .world
                .instances
                .get(instance)
                .expect("a new instance")
                .class,
        );
        for input in inputs {
            let name = Name::new(&input.name);
            let Some(property) = class.property(&name) else {
                tracing::warn!(target: super::LOG_TARGET, script = %class.name, "papyrus: the script has no property {name}");
                continue;
            };
            let Some(slot) = property.backing else {
                tracing::warn!(
                    target: super::LOG_TARGET,
                    script = %class.name,
                    "papyrus: the property {name} has accessors, its attached value is ignored"
                );
                continue;
            };
            let first_alias_drop = input.value.names_alias()
                && self
                    .diagnostics
                    .dropped_aliases
                    .insert((class.name.clone(), name.clone()));
            if first_alias_drop {
                tracing::debug!(
                    target: super::LOG_TARGET,
                    script = %class.name,
                    "papyrus: the property {name} names a quest alias the host did not resolve; it holds None"
                );
            }
            let value = properties::to_value(
                &input.value,
                &property.ty,
                &mut self.library,
                &mut self.world.forms,
            );
            self.world
                .instances
                .get_mut(instance)
                .expect("a new instance")
                .variables[slot] = value;
        }
    }
}

impl DescribeObject for ObjectContext<'_> {
    fn describe_object(&self, object: ObjectValue) -> String {
        self.world.describe_object(object)
    }
}

impl ObjectModel for ObjectContext<'_> {
    /// The object as `target`: through the instance it is seen through, through the chain of the
    /// known type of its form (kept as is), or through the first attached instance of that type.
    ///
    /// ASSUMED: a form known only by the type its properties declare fails a cast to a type that
    /// derives from the declared one; that type is a lower bound, and the real type may or may
    /// not derive from the target.
    fn cast_object(&mut self, object: ObjectValue, target: &Name) -> Option<ObjectValue> {
        let seen_through = object
            .instance
            .and_then(|id| self.world.instances.get(id))
            .is_some_and(|instance| instance.class.extends(target));
        if seen_through {
            return Some(object);
        }
        let form = self.world.forms.get(object.form);
        if let Some(known) = form.known_type() {
            let known_extends = known == target
                || self
                    .library
                    .class(known)
                    .is_ok_and(|class| class.extends(target));
            if known_extends {
                return Some(object);
            }
        }
        form.attached
            .iter()
            .copied()
            .find(|&id| {
                self.world
                    .instances
                    .get(id)
                    .is_some_and(|instance| instance.class.extends(target))
            })
            .map(|id| ObjectValue {
                form: object.form,
                instance: Some(id),
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::papyrus::opcode::Opcode;
    use crate::papyrus::properties::parse_properties;
    use crate::papyrus::test_pex::{ObjectBuilder, func, id, none, script, string};
    use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts, harness, host_form, traces};
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::{Context, SubscriberExt};

    /// Counts the events of one level logged while it is the default subscriber.
    #[derive(Clone)]
    struct LevelCount {
        level: tracing::Level,
        count: Arc<Mutex<usize>>,
    }

    impl LevelCount {
        fn new(level: tracing::Level) -> Self {
            Self {
                level,
                count: Arc::default(),
            }
        }

        fn get(&self) -> usize {
            *self.count.lock().unwrap()
        }
    }

    impl<S: tracing::Subscriber> Layer<S> for LevelCount {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if *event.metadata().level() == self.level {
                *self.count.lock().unwrap() += 1;
            }
        }
    }

    #[derive(Clone, Default)]
    struct AliasEvents(Arc<Mutex<Vec<(tracing::Level, String)>>>);

    impl<S: tracing::Subscriber> Layer<S> for AliasEvents {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            #[derive(Default)]
            struct Message(String);

            impl tracing::field::Visit for Message {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }

            let mut message = Message::default();
            event.record(&mut message);
            if message
                .0
                .contains("names a quest alias the host did not resolve")
            {
                self.0
                    .lock()
                    .unwrap()
                    .push((*event.metadata().level(), message.0));
            }
        }
    }

    #[test]
    fn every_error_kind_sits_at_its_own_index() {
        for (index, kind) in super::ErrorKind::ALL.iter().enumerate() {
            assert_eq!(*kind as usize, index, "{kind:?}");
        }
    }

    /// `OnActivate` divides by zero twice; two events run it, a second script once.
    #[test]
    fn a_repeated_error_is_logged_once_per_script_function_and_message_and_counted_every_time() {
        let divide = |name: &str| {
            script(name).function(
                func("OnActivate")
                    .local("n", "Int")
                    .op(
                        Opcode::IDiv,
                        [
                            id("n"),
                            crate::papyrus::test_pex::int(1),
                            crate::papyrus::test_pex::int(0),
                        ],
                    )
                    .op(
                        Opcode::IDiv,
                        [
                            id("n"),
                            crate::papyrus::test_pex::int(1),
                            crate::papyrus::test_pex::int(0),
                        ],
                    ),
            )
        };
        let mut harness = harness([divide("A"), divide("B")]);
        harness.attach("a", "A");
        harness.attach("b", "B");
        harness.run();
        harness.post("OnActivate", "a", &[]);
        harness.post("OnActivate", "a", &[]);
        harness.post("OnActivate", "b", &[]);
        let logged = LevelCount::new(tracing::Level::ERROR);
        let subscriber = tracing_subscriber::registry().with(logged.clone());

        tracing::subscriber::with_default(subscriber, || harness.run());

        assert_eq!(logged.get(), 2);
        let stats = harness.vm.stats();
        assert_eq!(stats.errors, 6);
        assert_eq!(stats.errors_by_kind, [("Divide by zero", 6)]);
    }

    /// `Parent` extends `ObjectReference`, `Child` extends `Parent`, `Other` extends
    /// `ObjectReference`; each names itself through `Name()`.
    fn hierarchy() -> Scripts {
        let named = |builder: ObjectBuilder, name: &str| {
            builder.function(func("Name").returns("String").ret(string(name)))
        };
        Scripts::with_base_types()
            .add(named(script("Parent").parent("ObjectReference"), "parent"))
            .add(named(script("Child").parent("Parent"), "child"))
            .add(named(script("Other").parent("ObjectReference"), "other"))
            .add(script("Unattached").parent("ObjectReference"))
    }

    /// Casts `self` (a `Child` on an `ObjectReference` form that also carries `Other`) to `ty`
    /// and traces the result and the `Name()` it answers.
    fn cast_self_to(ty: &str) -> Vec<String> {
        let probe = script("Probe").parent("Child").function(
            func("OnInit")
                .local("seen", ty)
                .local("name", "String")
                .op(Opcode::Cast, [id("seen"), id("self")])
                .trace(id("seen"))
                .method("Name", id("seen"), "name", vec![])
                .trace(id("name")),
        );
        let mut harness = Harness::new(hierarchy().add(probe));
        harness.attach(REF, "Probe");
        harness.attach(REF, "Other");
        traces(&harness.run())
    }

    #[test]
    fn an_upcast_within_the_script_chain_keeps_the_instance() {
        assert_eq!(cast_self_to("Parent"), ["[Probe <ref>]", "child"]);
    }

    #[test]
    fn a_cast_to_a_native_type_of_the_form_keeps_the_instance() {
        assert_eq!(cast_self_to("Form"), ["[Probe <ref>]", "child"]);
    }

    #[test]
    fn a_cast_to_another_attached_script_selects_its_instance() {
        assert_eq!(cast_self_to("Other"), ["[Other <ref>]", "other"]);
    }

    #[test]
    fn a_cast_to_an_unrelated_type_yields_none() {
        for ty in ["Unattached", "Actor"] {
            assert_eq!(cast_self_to(ty), ["None", ""], "{ty}");
        }
    }

    #[test]
    fn a_downcast_of_a_plain_form_value_finds_the_attached_script() {
        let probe = script("Probe").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("child", "Child")
                .local("name", "String")
                .op(Opcode::Cast, [id("child"), id("akActionRef")])
                .method("Name", id("child"), "name", vec![])
                .trace(id("name")),
        );
        let mut harness = Harness::new(hierarchy().add(probe));
        harness.attach(REF, "Probe");
        harness.attach("other", "Child");
        let other = harness
            .vm
            .form_value(&host_form("other", "ObjectReference"));
        harness.post("OnActivate", REF, &[other]);

        assert_eq!(traces(&harness.run()), ["child"]);
    }

    #[test]
    fn a_form_casts_along_its_native_type_chain() {
        let probe = script("Probe").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("actor", "Actor")
                .op(Opcode::Cast, [id("actor"), id("akActionRef")])
                .trace(id("actor")),
        );
        let mut harness = Harness::new(hierarchy().add(probe));
        harness.attach(REF, "Probe");
        let actor = harness.vm.form_value(&host_form("npc", "Actor"));
        let chair = harness
            .vm
            .form_value(&host_form("chair", "ObjectReference"));
        harness.post("OnActivate", REF, &[actor]);
        harness.post("OnActivate", REF, &[chair]);

        assert_eq!(traces(&harness.run()), ["[Actor <npc>]", "None"]);
    }

    /// The property `name` of type `ty`, filled with `value`.
    fn object_property(name: &str, value: &str) -> String {
        format!(r#"{{"name": "{name}", "type": "object", "value": {value}}}"#)
    }

    /// Casts the form `door`, known only from the properties `declarations` names with their
    /// declared types and fills in that order, to `ty` through the first property.
    fn cast_property_form_to(ty: &str, declarations: &[(&str, &str)]) -> Vec<String> {
        let first = format!("::{}_var", declarations[0].0);
        let mut probe = script("Probe").parent("ObjectReference").function(
            func("OnInit")
                .local("seen", ty)
                .op(Opcode::Cast, [id("seen"), id(&first)])
                .trace(id("seen")),
        );
        for (name, declared) in declarations {
            let backing = format!("::{name}_var");
            probe = probe
                .variable(&backing, declared, none())
                .auto_property(name, declared, &backing);
        }
        let entries: Vec<_> = declarations
            .iter()
            .map(|(name, _)| object_property(name, r#"{"form_key": "door", "alias": -1}"#))
            .collect();
        let properties = parse_properties(&format!("[{}]", entries.join(","))).unwrap();
        let quest = script("Quest")
            .parent("Form")
            .function(func("IsRunningUnbound").native().returns("Bool"));
        let mut harness = Harness::new(hierarchy().add(quest).add(probe));
        harness.attach_with(REF, "Probe", &properties);
        traces(&harness.run())
    }

    const THING: (&str, &str) = ("Thing", "Form");
    const DOOR: (&str, &str) = ("Door", "ObjectReference");
    const QUEST: (&str, &str) = ("Quest", "Quest");

    #[test]
    fn a_property_form_takes_the_most_derived_declared_type_in_either_order() {
        for order in [[THING, DOOR], [DOOR, THING]] {
            assert_eq!(
                cast_property_form_to("ObjectReference", &order),
                ["[ObjectReference <door>]"],
                "{order:?}"
            );
        }
    }

    #[test]
    fn a_property_form_casts_to_an_ancestor_of_its_declared_type() {
        assert_eq!(
            cast_property_form_to("Form", &[THING, DOOR]),
            ["[ObjectReference <door>]"]
        );
    }

    #[test]
    fn a_property_form_does_not_cast_below_its_declared_type() {
        for ty in ["Actor", "Parent"] {
            assert_eq!(cast_property_form_to(ty, &[THING, DOOR]), ["None"], "{ty}");
        }
    }

    #[test]
    fn contradicting_declarations_give_a_property_form_their_nearest_common_ancestor() {
        for order in [[DOOR, QUEST], [QUEST, DOOR]] {
            assert_eq!(
                cast_property_form_to("Form", &order),
                ["[Form <door>]"],
                "{order:?}"
            );
            assert_eq!(cast_property_form_to("ObjectReference", &order), ["None"]);
        }
    }

    #[test]
    fn a_registered_form_keeps_its_native_type_whatever_properties_declare() {
        let probe = script("Probe")
            .parent("ObjectReference")
            .variable("::Thing_var", "Form", none())
            .auto_property("Thing", "Form", "::Thing_var")
            .function(func("OnInit").trace(id("::Thing_var")));
        let mut harness = Harness::new(hierarchy().add(probe));
        harness.vm.form_value(&host_form("door", "Actor"));
        let properties = parse_properties(&format!(
            "[{}]",
            object_property("Thing", r#"{"form_key": "door", "alias": -1}"#)
        ))
        .unwrap();
        harness.attach_with(REF, "Probe", &properties);

        assert_eq!(traces(&harness.run()), ["[Actor <door>]"]);
    }

    /// Two references carry the same script with an alias value: the property holds None and
    /// the drop is logged once, at debug level.
    #[test]
    fn an_alias_value_fills_none_and_is_logged_at_debug_once_per_script_property() {
        let probe = script("Probe")
            .parent("ObjectReference")
            .variable("::Al_var", "Form", none())
            .variable("::Als_var", "Form[]", none())
            .auto_property("Al", "Form", "::Al_var")
            .auto_property("Als", "Form[]", "::Als_var")
            .function(func("OnInit").trace(id("::Al_var")).trace(id("::Als_var")));
        let properties = parse_properties(&format!(
            "[{}, {}]",
            object_property("Al", r#"{"form_key": "quest", "alias": 3}"#),
            r#"{"name": "Als", "type": "object_array", "value": [{"form_key": "quest", "alias": 4}]}"#
        ))
        .unwrap();
        let mut harness = Harness::new(hierarchy().add(probe));
        let logged = AliasEvents::default();
        let subscriber = tracing_subscriber::registry().with(logged.clone());

        tracing::subscriber::with_default(subscriber, || {
            harness.attach_with("a", "Probe", &properties);
            harness.attach_with("b", "Probe", &properties);
        });

        assert_eq!(traces(&harness.run()), ["None", "[None]", "None", "[None]"]);
        let events = logged.0.lock().unwrap();
        let warnings: Vec<_> = events
            .iter()
            .filter(|(level, _)| *level == tracing::Level::WARN)
            .map(|(_, message)| message)
            .collect();
        assert!(warnings.is_empty(), "alias warnings: {warnings:?}");
        let debug = events
            .iter()
            .filter(|(level, _)| *level == tracing::Level::DEBUG)
            .count();
        assert_eq!(debug, 2, "one per property, not per reference: {events:?}");
    }
}
