//! Which forms the machine's live values still name. An `InputEnableLayer` has no owner but the
//! values that name it; when the last of them is gone the layer ends, as it does in the original
//! when its last reference goes.

use std::collections::HashSet;

use super::machine::Machine;
use super::object::FormHandle;
use super::scheduler::{Entry, Stack};
use super::value::Value;

/// Collects the forms named by values, each shared array and struct walked once.
#[derive(Default)]
struct Reach {
    forms: HashSet<FormHandle>,
    walked: HashSet<*const ()>,
}

impl Reach {
    fn value(&mut self, value: &Value) {
        match value {
            Value::Object(object) => {
                self.forms.insert(object.form);
            }
            Value::Array(array) => {
                if self.walked.insert(array.identity()) {
                    for item in &array.borrow().items {
                        self.value(item);
                    }
                }
            }
            Value::Struct(structure) => {
                if self.walked.insert(structure.identity()) {
                    for member in &structure.borrow().members {
                        self.value(member);
                    }
                }
            }
            Value::None | Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::Str(_) => {}
        }
    }

    fn values<'a>(&mut self, values: impl IntoIterator<Item = &'a Value>) {
        for value in values {
            self.value(value);
        }
    }

    fn stack(&mut self, stack: &Stack) {
        for frame in &stack.frames {
            self.values(&frame.locals);
            self.value(&frame.self_value);
        }
        self.values(&stack.result);
        match &stack.entry {
            Some(Entry::Event { delivery, .. }) => self.values(&delivery.args),
            Some(Entry::Call { callee, args }) => {
                self.value(&callee.self_value);
                self.values(args);
            }
            None => {}
        }
    }
}

impl Machine {
    /// Ends the input layers that no instance variable, stack or waiting event names. Called
    /// where values stop existing: when a stack ends and when instances are removed.
    pub fn release_unreferenced_layers(&mut self) {
        if self.world.input_layers.is_empty() {
            return;
        }
        let mut reach = Reach::default();
        for stack in self.stacks.values() {
            reach.stack(stack);
        }
        for (_, instance) in self.world.instances.iter_mut() {
            reach.values(&instance.variables);
            for delivery in &instance.deferred {
                reach.values(&delivery.args);
            }
        }
        let ended = self.world.input_layers.retain_referenced(&reach.forms);
        if ended > 0 {
            tracing::debug!(
                target: super::LOG_TARGET,
                "papyrus: {ended} input layer(s) ended, nothing names them any more"
            );
        }
    }
}
