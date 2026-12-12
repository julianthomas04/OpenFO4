//! Which animation subgraph an actor plays and where its clips are: the race's subgraph data
//! (`race_subgraphs`) chosen by perspective, role and keywords ([`SubgraphSelector`]), and the
//! clip names of that subgraph's behavior graph mapped onto converted clips ([`AnimPathResolver`]),
//! and the converted behavior files of a unit ([`BehaviorFiles`]).

mod behavior_files;
mod clip_catalog;
mod clip_names;
mod resolver;
mod selector;
mod subgraph;

pub use behavior_files::{BehaviorFileError, BehaviorFiles};
pub use clip_catalog::{ClipCatalog, ClipFailure, ClipUseError};
pub use clip_names::ClipNames;
pub use resolver::{AnimPathResolver, PathClipSource, SubgraphClips};
pub use selector::{Situation, SubgraphError, SubgraphSelector};
pub use subgraph::{Perspective, Role, Subgraph, SubgraphParseError};
