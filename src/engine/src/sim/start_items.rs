//! Dev switch `OPENFO4_GIVE_ITEMS`, for captures: stacks the player holds from the start, so a
//! screen can be shown with any inventory. Syntax: `<item>x<count>,<item>x<count>`, with the
//! conventions of [`super::container_overrides`]; bottle caps count as caps.

use super::SimWorld;
use super::container_overrides::{OverrideError, StoredKeys, entries, spelled_entries};
use super::containers::ContainerEntry;

pub const ENV_VAR: &str = "OPENFO4_GIVE_ITEMS";

/// The stacks `text` names; an empty text names none.
pub fn parse(text: &str) -> Result<Vec<ContainerEntry>, OverrideError> {
    entries(text)
}

/// The stacks the environment names, spelled as `stored` stores them; none when the variable is
/// unset.
pub fn from_env(stored: &impl StoredKeys) -> anyhow::Result<Vec<ContainerEntry>> {
    let Some(text) = crate::utils::optional_env_var(ENV_VAR) else {
        return Ok(Vec::new());
    };
    let stacks = parse(&text).map_err(|error| anyhow::anyhow!("{ENV_VAR}: {error}"))?;
    spelled_entries(ENV_VAR, stacks, stored)
}

impl SimWorld {
    /// The player receives `stacks` as a pickup would add them, without an event. A stack the
    /// player cannot receive (an item without a catalog entry, a leveled list) is left out with a
    /// warning; the rest is given.
    pub fn give_items(&mut self, stacks: &[ContainerEntry]) {
        for stack in stacks {
            match self.grant_units(&stack.item, stack.count) {
                Ok(()) => tracing::info!(
                    "{ENV_VAR}: the player holds {} x {}",
                    stack.count,
                    stack.item
                ),
                Err(error) => tracing::warn!(
                    "{ENV_VAR}: {} x {} left out: {error}",
                    stack.count,
                    stack.item
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::pipboy::test_support::definition;
    use crate::sim::pipboy::{CAPS_FORM_KEY, MarkerDiscoveryStart, PipBoyCatalog};
    use crate::sim::test_world::world_with;

    const GIZMO: &str = "0AB001:Test.esm";
    const UNKNOWN: &str = "0AB0FF:Test.esm";

    #[test]
    fn the_player_holds_the_given_stacks_and_caps_and_an_unknown_item_is_left_out() {
        let mut sim = world_with(&[]);
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![definition(GIZMO, "Flux Gizmo")],
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::Authored,
        );
        let stacks = parse(&format!("{GIZMO}x3, {UNKNOWN}x1, {CAPS_FORM_KEY}x40")).unwrap();

        sim.give_items(&stacks);

        let model = sim.pipboy_snapshot().model;
        let held: Vec<(&str, u32)> = model
            .inventory
            .items
            .iter()
            .map(|stack| (stack.name.as_str(), stack.count))
            .collect();
        assert_eq!(held, [("Flux Gizmo", 3)]);
        assert_eq!(model.caps, 40);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn a_malformed_list_is_refused() {
        assert_eq!(
            parse("gizmox2"),
            Err(OverrideError::NotAFormKey("gizmo".to_owned()))
        );
        assert_eq!(parse(" "), Ok(Vec::new()));
    }
}
