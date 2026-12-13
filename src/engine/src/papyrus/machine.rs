//! The state of the virtual machine and its lifecycle operations: attaching and detaching script
//! instances, error reporting and the object model casts consult.

use std::collections::{BTreeMap, VecDeque};

use crate::random::RandomSource;

use super::library::{Library, LoadError};
use super::name::Name;
use super::natives::NativeTable;
use super::object::{FormHandle, Instance, InstanceId, World};
use super::properties::{self, PropertyInput};
use super::scheduler::{FrameBody, Stack, StackId};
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

#[derive(Debug, Default)]
pub(crate) struct Diagnostics {
    pub errors: u64,
    pub instructions: u64,
    /// Calls of native functions without an implementation, by `Script.Function`.
    pub unbound_natives: BTreeMap<String, u64>,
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

    /// Logs a script error with where the stack is and counts it.
    pub fn report(&mut self, stack: &Stack, message: &str) {
        self.diagnostics.errors += 1;
        let location = stack
            .frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.body {
                FrameBody::Script { function, pc, .. } => Some((frame, function, *pc)),
                FrameBody::StateChange { .. } => None,
            });
        let Some((frame, function, pc)) = location else {
            tracing::error!("papyrus: {message}");
            return;
        };
        let state = frame
            .instance
            .and_then(|id| self.world.instances.get(id))
            .map_or_else(|| function.state.to_string(), |i| i.state.to_string());
        let instruction = pc.saturating_sub(1);
        tracing::error!(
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
        let key = format!("{script}.{function}");
        let count = self
            .diagnostics
            .unbound_natives
            .entry(key.clone())
            .or_insert(0);
        if *count == 0 {
            tracing::warn!("papyrus: the native function {key} is not implemented");
        }
        *count += 1;
    }

    fn apply_properties(&mut self, instance: InstanceId, inputs: &[PropertyInput]) {
        let class = std::rc::Rc::clone(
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
                tracing::warn!(script = %class.name, "papyrus: the script has no property {name}");
                continue;
            };
            let super::class::PropertyAccess::Auto { slot } = property.access else {
                tracing::warn!(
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
    /// The object as `target`: through the instance it is seen through, through the native type
    /// chain of its form (kept as is), or through the first attached instance of that type.
    fn cast_object(&mut self, object: ObjectValue, target: &Name) -> Option<ObjectValue> {
        let seen_through = object
            .instance
            .and_then(|id| self.world.instances.get(id))
            .is_some_and(|instance| instance.class.extends(target));
        if seen_through {
            return Some(object);
        }
        let form = self.world.forms.get(object.form);
        if let Some(native) = &form.native_type {
            let native_extends = native == target
                || self
                    .library
                    .class(native)
                    .is_ok_and(|class| class.extends(target));
            if native_extends {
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
