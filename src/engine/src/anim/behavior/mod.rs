//! Interpreter for converted Havok behavior graphs. Generic over actors: the caller supplies clips
//! ([`ClipSource`]) and referenced behaviors ([`BehaviorResolver`]), sets variables and sends
//! events; each tick yields a local pose, annotations and the events the graph raised.

mod clips;
mod compile;
mod expr;
pub mod format;
mod graph;
mod instance;
mod machine_facts;
mod names;
mod report;
mod runtime;
#[cfg(test)]
pub(crate) mod tests;

pub use clips::{BehaviorResolver, BoundClip, ClipSource};
pub(crate) use compile::compile_with_identity;
pub use compile::{CompileError, compile};
pub use expr::{ExprError, ExprErrorKind};
pub use graph::{
    ClipFacts, CompiledBehavior, DroppedPayload, EnteredMachine, EnteredPath, IgnoredStart,
    MachineStart, NodeId, PathEnd,
};
pub use instance::ClipBindFault;
pub use instance::{
    AnimOutput, AnnotationFilter, BehaviorInstance, SwapBlend, SwapError, UnanimatedChannels,
};
pub use machine_facts::{EffectFacts, MachineFacts, StateFacts, TransitionFacts};
pub use names::{
    EventId, MaskId, NameTable, PointerTarget, PropertyId, Value, ValueSlot, VariableError,
    VariableId, VariableStore,
};
pub use report::{GraphReport, Issue, NodeLabel, ReportEntry};
pub use runtime::RootMotionStep;
pub use runtime::{ActiveClip, Annotation};
