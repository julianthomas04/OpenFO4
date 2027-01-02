//! Papyrus, the game's scripting language: loading of the compiled `.pex` scripts and the virtual
//! machine that runs them.

/// The log target of everything the virtual machine and its host glue report, so a capture can be
/// checked from the log alone.
pub const LOG_TARGET: &str = "openfo4::papyrus";

#[cfg(test)]
mod animation_events_tests;
#[cfg(test)]
mod attack_events_tests;
#[cfg(test)]
mod attack_tests;
#[cfg(test)]
mod call_trace_tests;
mod class;
#[cfg(test)]
mod clock_scope_tests;
mod code;
pub mod controls;
pub mod effects;
pub mod error;
mod events;
pub use events::{animation_event_name, same_animation_event};
mod exec;
mod input_layers;
mod library;
mod link;
mod machine;
pub mod name;
mod native_arg_trace;
#[cfg(test)]
mod native_arg_trace_tests;
mod natives;
mod object;
pub mod opcode;
pub mod pex;
pub mod properties;
mod reader;
#[cfg(test)]
mod real_install_tests;
mod references;
mod registrations;
mod scheduler;
#[cfg(test)]
pub(crate) mod test_pex;
#[cfg(test)]
pub(crate) mod test_vm;
mod types;
pub mod value;
mod variables;
mod vm;

pub use controls::{ControlSet, PlayerControl};
pub use effects::{
    FadeColour, HostForm, HostIdentity, HostView, NoQuests, NoSounds, QuestHost, QuestHostError,
    QuestResult, ScreenFadeRequest, ScriptEffect, SitState, SoundHost, SoundRequest, StartedSound,
    VariableReader,
};
pub use error::{PexError, PexErrorKind};
pub use library::{LoadError, ScriptOutline, ScriptSource};
pub use link::{InstructionProblem, LinkError};
pub use name::Name;
pub use opcode::Opcode;
pub use pex::PexFile;
pub use properties::{PropertyError, PropertyInput, PropertyValue, parse_properties};
pub use scheduler::{Budget, InstructionBudget, LatentToken, Origin, StackId, TimeBudget};
pub use value::Value;
pub use vm::{
    AttachError, CallError, ListenChange, ScriptVariable, ScriptVm, UnknownLatent, UnknownVariable,
    VariableValue, VmStats,
};
