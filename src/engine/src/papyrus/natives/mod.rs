//! Native functions: the functions a `.pex` file declares `native`, implemented here. One table
//! keyed by declaring script and function name, built from a static slice per file.

mod actor;
mod debug;
mod game;
mod object_reference;
mod script_object;
mod utility;

use std::collections::HashMap;

use crate::random::RandomSource;

use super::effects::{HostForm, HostIdentity, HostView, ScriptEffect};
use super::name::Name;
use super::object::{InstanceId, World};
use super::scheduler::LatentToken;
use super::value::{self, ObjectValue, Value};

pub(crate) type NativeFn = fn(&mut NativeCall<'_>) -> Result<NativeOutcome, NativeError>;

pub(crate) struct NativeEntry {
    pub script: &'static str,
    pub function: &'static str,
    pub call: NativeFn,
}

/// What a native call does to the calling stack.
pub(crate) enum NativeOutcome {
    Return(Value),
    /// A latent wait for game seconds, advanced by the `dt` of each run.
    Wait {
        seconds: f32,
    },
    /// A latent wait until the host completes the token.
    #[allow(
        dead_code,
        reason = "no native of the first set waits on the host; the variant is the contract for those that will"
    )]
    Host(LatentToken),
    /// `GotoState`: leave the current state of the instance and enter `state`.
    ChangeState {
        instance: InstanceId,
        state: Name,
    },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum NativeError {
    #[error("argument {index} is missing")]
    MissingArgument { index: usize },
    #[error("argument {index} is not an object")]
    NotAnObject { index: usize },
    #[error("it was called without an object")]
    NoSelf,
    #[error("it needs a script instance, but was called on a form without one")]
    NoInstance,
}

/// Everything a native sees: its self object, its arguments, the world, the host and the sinks.
pub(crate) struct NativeCall<'a> {
    pub self_value: Value,
    pub args: &'a [Value],
    pub world: &'a mut World,
    pub host: &'a dyn HostView,
    pub effects: &'a mut Vec<ScriptEffect>,
    pub random: &'a mut dyn RandomSource,
    /// The token of this call should it wait on the host; a native hands it to the host in the
    /// effect that starts the work and returns [`NativeOutcome::Host`] with it.
    #[allow(
        dead_code,
        reason = "no native of the first set waits on the host; the field is the contract for those that will"
    )]
    pub latent_token: LatentToken,
}

pub(crate) struct NativeTable {
    entries: HashMap<(Name, Name), NativeFn>,
}

impl NativeTable {
    pub fn standard() -> Self {
        let mut table = Self {
            entries: HashMap::new(),
        };
        for slice in [
            actor::NATIVES,
            debug::NATIVES,
            game::NATIVES,
            object_reference::NATIVES,
            script_object::NATIVES,
            utility::NATIVES,
        ] {
            table.add(slice);
        }
        table
    }

    pub fn add(&mut self, entries: &[NativeEntry]) {
        for entry in entries {
            self.entries.insert(
                (Name::new(entry.script), Name::new(entry.function)),
                entry.call,
            );
        }
    }

    pub fn get(&self, script: &Name, function: &Name) -> Option<NativeFn> {
        self.entries
            .get(&(script.clone(), function.clone()))
            .copied()
    }
}

impl NativeCall<'_> {
    fn arg(&self, index: usize) -> Result<&Value, NativeError> {
        self.args
            .get(index)
            .ok_or(NativeError::MissingArgument { index })
    }

    pub fn int(&self, index: usize) -> Result<i32, NativeError> {
        self.arg(index).map(value::to_int)
    }

    pub fn float(&self, index: usize) -> Result<f32, NativeError> {
        self.arg(index).map(value::to_float)
    }

    pub fn bool(&self, index: usize) -> Result<bool, NativeError> {
        self.arg(index).map(Value::is_truthy)
    }

    pub fn string(&self, index: usize) -> Result<String, NativeError> {
        let arg = self.arg(index)?;
        Ok(value::display(arg, &*self.world))
    }

    /// An object argument; `None` when the script passed None.
    pub fn object(&self, index: usize) -> Result<Option<ObjectValue>, NativeError> {
        match self.arg(index)? {
            Value::None => Ok(None),
            Value::Object(object) => Ok(Some(*object)),
            _ => Err(NativeError::NotAnObject { index }),
        }
    }

    pub fn self_object(&self) -> Result<ObjectValue, NativeError> {
        self.self_value.as_object().ok_or(NativeError::NoSelf)
    }

    pub fn self_identity(&self) -> Result<HostIdentity, NativeError> {
        Ok(self.identity(self.self_object()?))
    }

    pub fn self_instance(&self) -> Result<InstanceId, NativeError> {
        self.self_object()?.instance.ok_or(NativeError::NoInstance)
    }

    pub fn identity(&self, object: ObjectValue) -> HostIdentity {
        self.world.identity(object.form).clone()
    }

    pub fn host_object(&mut self, form: Option<HostForm>) -> Value {
        form.map_or(Value::None, |form| self.world.host_object(&form))
    }

    pub fn emit(&mut self, effect: ScriptEffect) {
        self.effects.push(effect);
    }
}

fn done() -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::Return(Value::None))
}

fn returns(value: Value) -> Result<NativeOutcome, NativeError> {
    Ok(NativeOutcome::Return(value))
}
