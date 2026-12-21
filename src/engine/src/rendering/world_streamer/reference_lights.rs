//! The placed lights of a cell by the reference that placed them, so a script's `Disable` and
//! `Enable` can reach a reference's lights without touching their place in the cell's light
//! vector: `LightKey`, shadow sources and model-light animation address lights by that index.

use std::collections::HashMap;

use crate::sim::EntityId;

/// The indices into a cell's light vector of the lights each reference placed.
#[derive(Default)]
pub(super) struct RefLights {
    pub(super) by_ref: HashMap<EntityId, Vec<u32>>,
}
