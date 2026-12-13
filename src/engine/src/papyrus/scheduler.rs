//! Script stacks and the budget-bounded scheduling of them.

/// A script stack. Ids are never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct StackId(u64);
