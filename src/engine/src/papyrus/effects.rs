//! The boundary to the host: what scripts may ask about the world and what they ask it to do.

/// How the host names a form: its own id when it has one, and the textual form key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostIdentity {
    pub host_id: Option<u64>,
    pub key: String,
}

/// A form the host knows, with the native script type of its kind (`ObjectReference`, `Actor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostForm {
    pub identity: HostIdentity,
    pub native_type: String,
}

/// Read-only questions the natives ask the host. One production implementation in the engine,
/// one fake in the tests: the virtual machine must not depend on engine state.
pub trait HostView {
    fn player(&self) -> Option<HostForm>;
    fn is_enabled(&self, form: &HostIdentity) -> bool;
    /// The reference linked to `form`, through `keyword` or through the unnamed link.
    fn linked_ref(&self, form: &HostIdentity, keyword: Option<&HostIdentity>) -> Option<HostForm>;
    fn is_3d_loaded(&self, form: &HostIdentity) -> bool;
    fn is_in_combat(&self, form: &HostIdentity) -> bool;
    fn is_destroyed(&self, form: &HostIdentity) -> bool;
}

/// What a script asks the host to do. Effects come out of a run in the order they were made.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEffect {
    Notify(String),
    Trace {
        text: String,
        severity: i32,
    },
    MessageBox(String),
    PlayAnimation {
        target: HostIdentity,
        name: String,
    },
    /// `default_processing_only`: the target does its default activation without telling its
    /// own scripts.
    Activate {
        target: HostIdentity,
        activator: Option<HostIdentity>,
        default_processing_only: bool,
    },
    SetEnabled {
        target: HostIdentity,
        enabled: bool,
    },
    BlockActivation {
        target: HostIdentity,
        blocked: bool,
        hide_text: bool,
    },
    SetDestroyed {
        target: HostIdentity,
        destroyed: bool,
    },
}
