//! The state of the virtual machine and its lifecycle operations: attaching and detaching script
//! instances, error reporting and the object model casts consult.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::random::RandomSource;

use super::library::{Library, LoadError};
use super::name::Name;
use super::natives::NativeTable;
use super::object::{FormHandle, Instance, InstanceId, World};
use super::properties::{self, PropertyInput};
use super::scheduler::{Stack, StackId};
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
    pub random: Box<dyn RandomSource>,
    pub diagnostics: Diagnostics,
}

/// Distinct errors the machine remembers having logged. Messages carry numbers (indices,
/// lengths), so the set needs a bound; errors first seen past it are counted, not logged.
const MAX_LOGGED_ERRORS: usize = 4096;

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
}

impl Diagnostics {
    /// Counts an error; `true` when it is the first of its script, function and message, which
    /// is the one to log.
    fn count_error(&mut self, script: &Name, function: &Name, message: &str) -> bool {
        self.errors += 1;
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
        let init = self.spawn_event(id, Name::new(ON_INIT), Vec::new());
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
    /// dropped; the object is gone, so nothing can continue in it.
    pub fn detach(&mut self, form: FormHandle) {
        let attached = std::mem::take(&mut self.world.forms.get_mut(form).attached);
        for instance in attached {
            let victims: Vec<StackId> = self
                .stacks
                .values()
                .filter(|stack| {
                    stack.frames.iter().any(|f| f.instance == Some(instance))
                        || stack.entry.as_ref().is_some_and(|e| e.instance == instance)
                })
                .map(|stack| stack.id)
                .collect();
            for victim in victims {
                self.kill(victim);
            }
            self.world.instances.remove(instance);
        }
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

    /// Counts a script error and logs it with where the stack is, once per script, function and
    /// message: a script repeating an error in a loop or on every event would flood the log.
    pub fn report(&mut self, stack: &Stack, message: &str) {
        let Some(frame) = stack.frames.last() else {
            let nowhere = Name::new("");
            if self.diagnostics.count_error(&nowhere, &nowhere, message) {
                tracing::error!(target: super::LOG_TARGET, "papyrus: {message}");
            }
            return;
        };
        let function = &frame.function;
        if !self
            .diagnostics
            .count_error(&function.script, &function.name, message)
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

    /// Counts the error events logged while it is the default subscriber.
    #[derive(Clone, Default)]
    struct ErrorCount(Arc<Mutex<usize>>);

    impl<S: tracing::Subscriber> Layer<S> for ErrorCount {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if *event.metadata().level() == tracing::Level::ERROR {
                *self.0.lock().unwrap() += 1;
            }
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
        let logged = ErrorCount::default();
        let subscriber = tracing_subscriber::registry().with(logged.clone());

        tracing::subscriber::with_default(subscriber, || harness.run());

        assert_eq!(*logged.0.lock().unwrap(), 2);
        assert_eq!(harness.vm.stats().errors, 6);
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

    /// Casts the form `door`, known only from the properties `Thing` (declared `Form`) and
    /// `Door` (declared `ObjectReference`), filled in the order `properties` names them, to `ty`.
    fn cast_property_form_to(ty: &str, properties: [&str; 2]) -> Vec<String> {
        let probe = script("Probe")
            .parent("ObjectReference")
            .variable("::Thing_var", "Form", none())
            .variable("::Door_var", "ObjectReference", none())
            .auto_property("Thing", "Form", "::Thing_var")
            .auto_property("Door", "ObjectReference", "::Door_var")
            .function(
                func("OnInit")
                    .local("seen", ty)
                    .op(Opcode::Cast, [id("seen"), id("::Thing_var")])
                    .trace(id("seen")),
            );
        let entries = properties.map(|name| {
            format!(r#"{{"name": "{name}", "type": "object", "value": {{"form_key": "door", "alias": -1}}}}"#)
        });
        let properties = parse_properties(&format!("[{}]", entries.join(","))).unwrap();
        let mut harness = Harness::new(hierarchy().add(probe));
        harness.attach_with(REF, "Probe", &properties);
        traces(&harness.run())
    }

    #[test]
    fn a_property_form_takes_the_narrowest_declared_type_in_either_order() {
        for order in [["Thing", "Door"], ["Door", "Thing"]] {
            assert_eq!(
                cast_property_form_to("ObjectReference", order),
                ["[ObjectReference <door>]"],
                "{order:?}"
            );
        }
    }

    #[test]
    fn a_property_form_casts_to_an_ancestor_of_its_declared_type() {
        assert_eq!(
            cast_property_form_to("Form", ["Thing", "Door"]),
            ["[ObjectReference <door>]"]
        );
    }

    #[test]
    fn a_property_form_does_not_cast_below_its_declared_type() {
        for ty in ["Actor", "Parent"] {
            assert_eq!(
                cast_property_form_to(ty, ["Thing", "Door"]),
                ["None"],
                "{ty}"
            );
        }
    }
}
