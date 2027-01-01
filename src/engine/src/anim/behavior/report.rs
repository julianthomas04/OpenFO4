//! Everything the interpreter cannot run as authored, collected at load time so no unsupported
//! content goes unnoticed.

use std::fmt;

use super::format::VariableType;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeLabel {
    pub id: i32,
    pub class: String,
    pub name: Option<String>,
}

impl fmt::Display for NodeLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{} {name:?} (#{})", self.class, self.id),
            None => write!(f, "{} (#{})", self.class, self.id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Issue {
    #[error("class {class} is not supported")]
    UnsupportedClass { class: String },
    #[error("class {class} is not decoded by the installer (opaque node)")]
    OpaqueNode { class: String },
    #[error("pose-refinement node {class} is skipped")]
    PoseRefinementSkipped { class: String },
    #[error("fields do not match the schema: {error}")]
    MalformedNode { error: String },
    #[error("node id {id} is outside the file's {count} nodes")]
    DanglingNode { id: i32, count: usize },
    #[error("{member} refers to node #{target} ({class}), which is not a {expected}")]
    RoleMismatch {
        member: String,
        target: i32,
        class: String,
        expected: &'static str,
    },
    #[error("event id {id} is outside the file's {count} events")]
    UnknownEvent { id: i32, count: usize },
    #[error("transition to unknown state id {state_id}")]
    UnknownState { state_id: i32 },
    #[error("binding on {member:?} is not supported")]
    UnsupportedBinding { member: String },
    #[error("binding on {member:?} reads a {ty:?} value, which the member cannot hold")]
    BindingType { member: String, ty: VariableType },
    #[error("binding on {member:?} uses {kind} index {index}, outside the file's {count}")]
    UnknownBindingSource {
        member: String,
        kind: &'static str,
        index: i32,
        count: usize,
    },
    #[error("character property {name:?} is not defined by the character")]
    UnknownProperty { name: String },
    #[error(
        "{kind} {name:?} is declared as {declared:?} elsewhere but as {ty:?} here; keeping {declared:?}"
    )]
    TypeConflict {
        kind: &'static str,
        name: String,
        declared: VariableType,
        ty: VariableType,
    },
    #[error("initial value of {name:?} does not match its type: {value}")]
    BadInitialValue { name: String, value: String },
    #[error("expression {expression:?}: {error}")]
    Expression { expression: String, error: String },
    #[error("bone {bone:?} is not in the skeleton")]
    UnknownBone { bone: String },
    #[error("animation {animation:?} could not be resolved")]
    UnresolvedClip { animation: String },
    #[error("animation {animation:?} is bound to a skeleton of {joints} joints, not {expected}")]
    ClipSkeletonMismatch {
        animation: String,
        joints: usize,
        expected: usize,
    },
    #[error("behavior {name:?} could not be resolved")]
    UnresolvedBehavior { name: String },
    #[error("behavior {name:?} references itself")]
    RecursiveBehavior { name: String },
    #[error("schema {found} is not supported (expected {expected})")]
    UnsupportedSchema { found: u32, expected: u32 },
    #[error("node #{id} is part of a reference cycle")]
    ReferenceCycle { id: i32 },
    #[error("root node id {root} is not a generator of this file")]
    BadRoot { root: i32 },
    #[error("{feature} is ignored")]
    IgnoredFeature { feature: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReportEntry {
    /// Source file of the graph, as written by the installer.
    pub file: String,
    pub node: Option<NodeLabel>,
    pub issue: Issue,
}

impl fmt::Display for ReportEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.node {
            Some(node) => write!(f, "{}: {node}: {}", self.file, self.issue),
            None => write!(f, "{}: {}", self.file, self.issue),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GraphReport {
    entries: Vec<ReportEntry>,
}

impl GraphReport {
    pub fn push(&mut self, file: &str, node: Option<NodeLabel>, issue: Issue) {
        self.entries.push(ReportEntry {
            file: file.to_owned(),
            node,
            issue,
        });
    }

    pub fn entries(&self) -> &[ReportEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn extend(&mut self, other: &GraphReport) {
        self.entries.extend_from_slice(&other.entries);
    }

    /// One warning per entry, prefixed with `owner`. A behavior the resolver could not give is not
    /// logged: the resolver names it with the file that refers to it.
    pub fn log(&self, owner: &str) {
        let logged = self
            .entries
            .iter()
            .filter(|entry| !matches!(entry.issue, Issue::UnresolvedBehavior { .. }));
        for entry in logged {
            tracing::warn!("behavior: {owner}: {entry}");
        }
    }
}
