//! Behavior graphs of placed world objects (furniture, doors and the like): which objects run one,
//! and the running instance an object owns. Objects off the allow-list play their clips by name.

pub mod allow_list;
mod graphs;
pub mod model_index;
mod rig_clips;
mod running;
#[cfg(test)]
pub(crate) mod test_support;

pub use graphs::{GraphLoadError, GraphUnavailable, ObjectGraphs};
pub use rig_clips::RigClips;
pub use running::{EventReply, IgnoredEvent, ObjectGraph};
