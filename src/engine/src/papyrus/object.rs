//! The forms the scripts know and the script instances attached to them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use super::class::ScriptClass;
use super::effects::{HostForm, HostIdentity};
use super::events::Delivery;
use super::input_layers::InputLayers;
use super::name::Name;
use super::registrations::Registrations;
use super::scheduler::StackId;
use super::value::{DescribeObject, ObjectValue, Value};

/// A form known to the virtual machine. Handles stay valid for the life of the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FormHandle(u32);

/// A script instance. The generation tells a detached instance from a later one in its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InstanceId {
    index: u32,
    generation: u32,
}

pub(crate) struct FormEntry {
    pub identity: HostIdentity,
    /// Unknown for forms that only appear in property values.
    pub native_type: Option<Name>,
    /// The native types the properties holding the form declare (the native base of each
    /// declared type), each once.
    pub declared_native_types: Vec<Name>,
    /// The type of the form those declarations imply; the real type is it or derives from it.
    pub declared_native_type: Option<Name>,
    /// In attachment order.
    pub attached: Vec<InstanceId>,
}

impl FormEntry {
    /// The type calls, property access and casts of the form go through: the native type the
    /// host reported, else the native type its properties declare.
    pub fn known_type(&self) -> Option<&Name> {
        self.native_type
            .as_ref()
            .or(self.declared_native_type.as_ref())
    }
}

#[derive(Default)]
pub(crate) struct FormTable {
    entries: Vec<FormEntry>,
    by_key: HashMap<String, FormHandle>,
}

pub(crate) struct Instance {
    pub class: Rc<ScriptClass>,
    pub form: FormHandle,
    pub variables: Vec<Value>,
    pub state: Name,
    /// The stack that may run code of this instance.
    pub lock_owner: Option<StackId>,
    /// Stacks waiting for the lock, served first come, first served.
    pub lock_waiters: VecDeque<StackId>,
    /// The stack running `OnInit`; events wait in `deferred` until it has returned.
    pub init_stack: Option<StackId>,
    pub deferred: Vec<Delivery>,
    pub timers: Vec<Timer>,
}

pub(crate) struct Timer {
    pub id: i32,
    pub remaining: f32,
    /// Orders timers that expire in the same run by when they were started.
    pub sequence: u64,
}

#[derive(Default)]
pub(crate) struct Instances {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

struct Slot {
    generation: u32,
    instance: Option<Instance>,
}

/// Forms and instances: everything natives may touch besides the host.
#[derive(Default)]
pub(crate) struct World {
    pub forms: FormTable,
    pub instances: Instances,
    pub registrations: Registrations,
    pub input_layers: InputLayers,
    /// Whether scripts last locked or unlocked each reference; the engine enforces no locks.
    pub lock_states: HashMap<FormHandle, bool>,
    /// References whose lock was read before any script set it, each reported once.
    pub reported_lock_reads: HashSet<FormHandle>,
    /// Messages shown without an answer, each reported once.
    pub reported_messages: HashSet<FormHandle>,
    next_timer_sequence: u64,
}

impl FormTable {
    /// The handle of a form the host reported, learning its host id. The native type it is
    /// reported as replaces the known one only when `extends(reported, known)` says it is that
    /// type or a descendant of it; a type the host reports later as a base never downgrades it.
    pub fn register(
        &mut self,
        form: &HostForm,
        extends: impl FnOnce(&Name, &Name) -> bool,
    ) -> FormHandle {
        let handle = self.by_key(&form.identity.key);
        let reported = Name::new(&form.native_type);
        let entry = &mut self.entries[handle.0 as usize];
        if form.identity.host_id.is_some() {
            entry.identity.host_id = form.identity.host_id;
        }
        if entry
            .native_type
            .as_ref()
            .is_none_or(|known| extends(&reported, known))
        {
            entry.native_type = Some(reported);
        }
        handle
    }

    /// The handle of the form with `key`, creating an entry the host has not reported yet.
    pub fn by_key(&mut self, key: &str) -> FormHandle {
        if let Some(&handle) = self.by_key.get(key) {
            return handle;
        }
        let handle = FormHandle(u32::try_from(self.entries.len()).expect("too many forms"));
        self.entries.push(FormEntry {
            identity: HostIdentity {
                host_id: None,
                key: key.to_owned(),
            },
            native_type: None,
            declared_native_types: Vec::new(),
            declared_native_type: None,
            attached: Vec::new(),
        });
        self.by_key.insert(key.to_owned(), handle);
        handle
    }

    /// Adds a native type a property declares for the form; `implied` gives the type all
    /// declarations so far imply, whatever order they came in.
    pub fn note_declared_native_type(
        &mut self,
        handle: FormHandle,
        ty: &Name,
        implied: impl FnOnce(&[Name]) -> Option<Name>,
    ) {
        let entry = &mut self.entries[handle.0 as usize];
        if entry.declared_native_types.contains(ty) {
            return;
        }
        entry.declared_native_types.push(ty.clone());
        entry.declared_native_type = implied(&entry.declared_native_types);
    }

    pub fn find(&self, identity: &HostIdentity) -> Option<FormHandle> {
        self.by_key.get(&identity.key).copied()
    }

    pub fn get(&self, handle: FormHandle) -> &FormEntry {
        &self.entries[handle.0 as usize]
    }

    pub fn get_mut(&mut self, handle: FormHandle) -> &mut FormEntry {
        &mut self.entries[handle.0 as usize]
    }
}

impl Instances {
    pub fn insert(&mut self, instance: Instance) -> InstanceId {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.instance = Some(instance);
            return InstanceId {
                index,
                generation: slot.generation,
            };
        }
        let index = u32::try_from(self.slots.len()).expect("too many script instances");
        self.slots.push(Slot {
            generation: 0,
            instance: Some(instance),
        });
        InstanceId {
            index,
            generation: 0,
        }
    }

    pub fn remove(&mut self, id: InstanceId) -> Option<Instance> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        let instance = slot.instance.take()?;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index);
        Some(instance)
    }

    pub fn get(&self, id: InstanceId) -> Option<&Instance> {
        let slot = self.slots.get(id.index as usize)?;
        (slot.generation == id.generation)
            .then_some(slot.instance.as_ref())
            .flatten()
    }

    pub fn get_mut(&mut self, id: InstanceId) -> Option<&mut Instance> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        slot.instance.as_mut()
    }

    pub fn values(&self) -> impl Iterator<Item = &Instance> {
        self.slots.iter().filter_map(|slot| slot.instance.as_ref())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (InstanceId, &mut Instance)> {
        self.slots
            .iter_mut()
            .enumerate()
            .filter_map(|(index, slot)| {
                let generation = slot.generation;
                slot.instance.as_mut().map(|instance| {
                    (
                        InstanceId {
                            index: index as u32,
                            generation,
                        },
                        instance,
                    )
                })
            })
    }

    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }
}

impl World {
    pub fn identity(&self, form: FormHandle) -> &HostIdentity {
        &self.forms.get(form).identity
    }

    /// An object value of a form the host reported; `extends` is as in [`FormTable::register`].
    pub fn host_object(
        &mut self,
        form: &HostForm,
        extends: impl FnOnce(&Name, &Name) -> bool,
    ) -> Value {
        Value::Object(ObjectValue {
            form: self.forms.register(form, extends),
            instance: None,
        })
    }

    /// Starts or restarts the timer `id` of an instance; a running timer with that id is replaced.
    pub fn start_timer(&mut self, instance: InstanceId, id: i32, seconds: f32) -> bool {
        let sequence = self.next_timer_sequence;
        let Some(instance) = self.instances.get_mut(instance) else {
            return false;
        };
        self.next_timer_sequence += 1;
        instance.timers.retain(|timer| timer.id != id);
        instance.timers.push(Timer {
            id,
            remaining: seconds,
            sequence,
        });
        true
    }

    pub fn cancel_timer(&mut self, instance: InstanceId, id: i32) -> bool {
        let Some(instance) = self.instances.get_mut(instance) else {
            return false;
        };
        instance.timers.retain(|timer| timer.id != id);
        true
    }
}

impl DescribeObject for World {
    /// ASSUMED: objects print as `[Type <form key>]`, the type being the script seen through or
    /// the known type of the form.
    fn describe_object(&self, object: ObjectValue) -> String {
        let form = self.forms.get(object.form);
        let script = object
            .instance
            .and_then(|id| self.instances.get(id))
            .map(|instance| instance.class.name.to_string());
        let type_name = script
            .or_else(|| form.known_type().map(ToString::to_string))
            .unwrap_or_else(|| "Form".to_owned());
        format!("[{type_name} <{}>]", form.identity.key)
    }
}

#[cfg(test)]
impl FormHandle {
    pub(crate) const fn for_tests(index: u32) -> Self {
        Self(index)
    }
}

#[cfg(test)]
impl InstanceId {
    pub(crate) fn for_tests(index: u32) -> Self {
        Self {
            index,
            generation: 0,
        }
    }
}
