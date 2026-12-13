//! [`ScriptVm`], the public face of the virtual machine: events in, effects out.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::random::RandomSource;

use super::effects::{HostForm, HostIdentity, HostView, ScriptEffect};
use super::library::{Library, LoadError, ScriptSource};
use super::machine::Machine;
use super::name::Name;
use super::natives::NativeTable;
use super::properties::PropertyInput;
use super::scheduler::{Budget, LatentToken, TimeBudget};
use super::value::Value;

/// Runs compiled Papyrus scripts attached to host forms. It never touches host state: the host
/// posts events, runs the machine once per frame with a budget and applies the returned effects.
/// Script errors are logged and counted, never returned.
pub struct ScriptVm {
    machine: Machine,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VmStats {
    pub stacks_alive: usize,
    pub instances: usize,
    pub instructions_executed: u64,
    pub errors: u64,
    /// Calls of native functions without an implementation, by `Script.Function`.
    pub unbound_natives: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("cannot attach the script {script}: {cause}")]
pub struct AttachError {
    pub script: String,
    pub cause: LoadError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no script waits on the latent token {0:?}")]
pub struct UnknownLatent(pub LatentToken);

impl ScriptVm {
    pub fn new(source: impl ScriptSource + 'static, random: Box<dyn RandomSource>) -> Self {
        Self::with_natives(source, random, NativeTable::standard())
    }

    pub(crate) fn with_natives(
        source: impl ScriptSource + 'static,
        random: Box<dyn RandomSource>,
        natives: NativeTable,
    ) -> Self {
        Self {
            machine: Machine::new(Library::new(Box::new(source)), natives, random),
        }
    }

    /// Makes a form known with its host id and native type, so casts and native calls on it work
    /// before any script is attached to it.
    pub fn register_form(&mut self, form: &HostForm) {
        self.machine.world.forms.register(form);
    }

    /// The form as an object value, for event arguments.
    pub fn form_value(&mut self, form: &HostForm) -> Value {
        self.machine.world.host_object(form)
    }

    /// Attaches an instance of `script` to the form; its `OnInit` runs in the next run.
    pub fn attach(
        &mut self,
        form: &HostForm,
        script: &str,
        properties: &[PropertyInput],
    ) -> Result<(), AttachError> {
        let handle = self.machine.world.forms.register(form);
        self.machine
            .attach(handle, &Name::new(script), properties)
            .map(|_| ())
            .map_err(|cause| AttachError {
                script: script.to_owned(),
                cause,
            })
    }

    /// Removes every script instance of the form; stacks running in them end.
    pub fn detach(&mut self, form: &HostIdentity) {
        if let Some(handle) = self.machine.world.forms.find(form) {
            self.machine.detach(handle);
        }
    }

    /// Sends an event to every script attached to the form; a form without scripts ignores it.
    pub fn post_event(&mut self, event: &str, target: &HostIdentity, args: &[Value]) {
        if let Some(handle) = self.machine.world.forms.find(target) {
            self.machine.post_event(handle, &Name::new(event), args);
        }
    }

    /// Resumes the stack waiting on a host-completed latent call with the call's result.
    pub fn complete_latent(
        &mut self,
        token: LatentToken,
        value: Value,
    ) -> Result<(), UnknownLatent> {
        if self.machine.complete_latent(token, value) {
            Ok(())
        } else {
            Err(UnknownLatent(token))
        }
    }

    /// Advances waits and timers by `dt` seconds, then runs scripts for at most `budget` of wall
    /// time.
    pub fn run(&mut self, dt: f32, budget: Duration, host: &dyn HostView) -> Vec<ScriptEffect> {
        self.run_with_budget(dt, &mut TimeBudget::new(budget), host)
    }

    pub fn run_with_budget(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        host: &dyn HostView,
    ) -> Vec<ScriptEffect> {
        self.machine.run(dt, budget, host)
    }

    pub fn stats(&self) -> VmStats {
        let diagnostics = &self.machine.diagnostics;
        VmStats {
            stacks_alive: self.machine.stacks.len(),
            instances: self.machine.world.instances.len(),
            instructions_executed: diagnostics.instructions,
            errors: diagnostics.errors,
            unbound_natives: diagnostics.unbound_natives.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn machine(&self) -> &Machine {
        &self.machine
    }
}
