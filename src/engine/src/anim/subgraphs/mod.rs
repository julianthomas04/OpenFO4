//! Which animation subgraph an actor plays and where its clips are: the race's subgraph data
//! (`race_subgraphs`) chosen by perspective, role and keywords ([`SubgraphSelector`]), and the
//! clip names of that subgraph's behavior graph mapped onto converted clips ([`AnimPathResolver`]).

mod clip_catalog;
mod clip_names;
mod resolver;
mod selector;
mod subgraph;

pub use clip_catalog::{ClipCatalog, ClipFailure};
pub use clip_names::ClipNames;
pub use resolver::AnimPathResolver;
pub use selector::{Situation, SubgraphError, SubgraphSelector};
pub use subgraph::{Perspective, Role, Subgraph, SubgraphParseError};
