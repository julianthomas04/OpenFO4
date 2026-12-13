//! What placed containers hold. The records come from the `containers` table at startup; each
//! placed reference gets its own inventory the first time it is looked into, rolled from its
//! record and kept for the session, also across cell unloads.

use std::collections::HashMap;
use std::sync::Arc;

use crate::leveled_items::{LeveledLists, resolve};
use crate::random::{SplitMix64, roll_seed};
use crate::utils::warn_once;

use super::inventory::{Inventory, ItemId, RemoveError};
use super::inventory_event::ItemGrantError;
use super::pipboy::PipBoyCatalog;
use super::refr_entity_id;

/// One entry of a container record: `count` units of an item or of a leveled list's roll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerEntry {
    /// An item or leveled list form key.
    pub item: String,
    pub count: u32,
}

/// A container record (`CONT`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerDefinition {
    pub form_key: String,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub open_sound: Option<String>,
    pub close_sound: Option<String>,
    /// The record's flag bits as stored; their meanings are not established yet.
    pub flags: u32,
    pub entries: Vec<ContainerEntry>,
}

/// Every container record, by form key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContainerCatalog {
    containers: HashMap<String, ContainerDefinition>,
}

impl ContainerCatalog {
    pub fn new(definitions: impl IntoIterator<Item = ContainerDefinition>) -> Self {
        Self {
            containers: definitions
                .into_iter()
                .map(|definition| (definition.form_key.clone(), definition))
                .collect(),
        }
    }

    pub fn get(&self, form_key: &str) -> Option<&ContainerDefinition> {
        self.containers.get(form_key)
    }

    pub fn len(&self) -> usize {
        self.containers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.containers.is_empty()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContainerFillError {
    #[error("container base {0} has no record")]
    UnknownBase(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContainerTakeError {
    #[error("container {0} has not been looked into")]
    NotFilled(String),
    #[error("the stack has no item record")]
    NoRecord,
    #[error(transparent)]
    Remove(#[from] RemoveError),
    #[error(transparent)]
    Grant(#[from] ItemGrantError),
}

/// The contents of every placed container looked into this session, by reference key.
#[derive(Debug, Default)]
pub struct ContainerStore {
    catalog: Arc<ContainerCatalog>,
    lists: Arc<LeveledLists>,
    /// Fixes every roll of the session: the same reference holds the same contents however often
    /// and in whatever order containers are looked into.
    session_seed: u64,
    inventories: HashMap<String, Inventory>,
}

impl ContainerStore {
    pub fn new(
        catalog: Arc<ContainerCatalog>,
        lists: Arc<LeveledLists>,
        session_seed: u64,
    ) -> Self {
        Self {
            catalog,
            lists,
            session_seed,
            inventories: HashMap::new(),
        }
    }

    /// The contents of the placed reference `ref_key` of the container record `base`, filled the
    /// first time it is asked for and the same on every later call.
    pub fn contents(
        &mut self,
        ref_key: &str,
        base: &str,
        items: &PipBoyCatalog,
        player_level: u32,
    ) -> Result<&Inventory, ContainerFillError> {
        if !self.inventories.contains_key(ref_key) {
            let definition = self
                .catalog
                .get(base)
                .ok_or_else(|| ContainerFillError::UnknownBase(base.to_owned()))?;
            let inventory = fill(
                ref_key,
                definition,
                &self.lists,
                items,
                player_level,
                self.session_seed,
            );
            tracing::debug!("{}", filled_log_line(ref_key, definition, &inventory));
            self.inventories.insert(ref_key.to_owned(), inventory);
        }
        Ok(&self.inventories[ref_key])
    }

    pub fn record(&self, base: &str) -> Option<&ContainerDefinition> {
        self.catalog.get(base)
    }

    /// The contents of `ref_key` if it was looked into.
    pub fn filled(&self, ref_key: &str) -> Option<&Inventory> {
        self.inventories.get(ref_key)
    }

    /// The contents of `ref_key` without `count` units of the stack `item`, and that stack's item
    /// record; the store is unchanged until [`commit`](Self::commit).
    pub(super) fn without_units(
        &self,
        ref_key: &str,
        item: ItemId,
        count: u32,
    ) -> Result<(Inventory, String), ContainerTakeError> {
        let inventory = self
            .inventories
            .get(ref_key)
            .ok_or_else(|| ContainerTakeError::NotFilled(ref_key.to_owned()))?;
        let form_key = inventory
            .item(item)
            .ok_or(RemoveError::MissingStack(item))?
            .form_key
            .clone()
            .ok_or(ContainerTakeError::NoRecord)?;
        let mut remaining = inventory.clone();
        remaining.remove_units(item, count)?;
        Ok((remaining, form_key))
    }

    pub(super) fn commit(&mut self, ref_key: &str, contents: Inventory) {
        self.inventories.insert(ref_key.to_owned(), contents);
    }
}

/// Rolls the contents of one placed container. Concrete entries become stacks; a leveled entry
/// rolls its list once with the reference's seed and its count multiplies the roll's. The
/// complete rules for several stacks per list are a later package. Unknown items and lists
/// that do not resolve are skipped, each logged once.
fn fill(
    ref_key: &str,
    definition: &ContainerDefinition,
    lists: &LeveledLists,
    items: &PipBoyCatalog,
    player_level: u32,
    session_seed: u64,
) -> Inventory {
    let mut rng = SplitMix64::new(roll_seed(session_seed, refr_entity_id(ref_key).0));
    let mut inventory = Inventory::default();
    for entry in &definition.entries {
        let (item, count) = if lists.get(&entry.item).is_some() {
            // Every leaf passes as an item here: a leaf the catalog lacks is skipped below, so
            // one unknown leaf does not void the whole list.
            match resolve(lists, &|_| true, &entry.item, player_level, &mut rng) {
                Ok(Some(stack)) => (stack.base, stack.count.saturating_mul(entry.count)),
                Ok(None) => continue,
                Err(error) => {
                    warn_once(&format!("container-list:{}", entry.item), || {
                        format!(
                            "container {}: leveled list {} adds nothing: {error}",
                            definition.form_key, entry.item
                        )
                    });
                    continue;
                }
            }
        } else {
            (entry.item.clone(), entry.count)
        };
        let Some(item_definition) = items.item(&item) else {
            warn_once(&format!("container-item:{item}"), || {
                format!(
                    "container {}: item {item} has no catalog entry and is left out",
                    definition.form_key
                )
            });
            continue;
        };
        if let Err(error) = inventory.add_units(item_definition, count) {
            tracing::warn!("container {ref_key}: {count} units of {item} are left out: {error}");
        }
    }
    inventory
}

fn filled_log_line(
    ref_key: &str,
    definition: &ContainerDefinition,
    contents: &Inventory,
) -> String {
    let stacks: Vec<String> = contents
        .items
        .iter()
        .map(|stack| format!("{} x {}", stack.name, stack.count))
        .collect();
    format!(
        "container: filled ref={ref_key} base={} stacks=[{}]",
        definition
            .editor_id
            .as_deref()
            .unwrap_or(definition.form_key.as_str()),
        stacks.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::leveled_items::{LeveledEntryRow, LeveledItemRow};
    use crate::sim::pipboy::test_support::definition;

    const CRATE: &str = "0C0001:Test.esm";
    const CRATE_REF: &str = "0C0F01:Test.esm";
    const WRENCH: &str = "0AA001:Test.esm";
    const SPANNER: &str = "0AA002:Test.esm";
    const HAMMER: &str = "0AA003:Test.esm";
    const UNKNOWN: &str = "0AA0FF:Test.esm";
    const TOOL_LIST: &str = "0B0001:Test.esm";
    const LEVEL: u32 = 1;

    fn items() -> PipBoyCatalog {
        PipBoyCatalog {
            items: vec![
                definition(WRENCH, "Pipe Wrench"),
                definition(SPANNER, "Spanner"),
                definition(HAMMER, "Hammer"),
            ],
            ..PipBoyCatalog::default()
        }
    }

    fn entry(item: &str, count: u32) -> ContainerEntry {
        ContainerEntry {
            item: item.to_owned(),
            count,
        }
    }

    fn container(entries: Vec<ContainerEntry>) -> ContainerDefinition {
        ContainerDefinition {
            form_key: CRATE.to_owned(),
            editor_id: Some("TestCrate".to_owned()),
            name: Some("Crate".to_owned()),
            open_sound: None,
            close_sound: None,
            flags: 0,
            entries,
        }
    }

    /// A list that rolls one of two tools with even chances, two units per roll.
    fn tool_list() -> LeveledLists {
        let tool = |target: &str| LeveledEntryRow {
            target: target.to_owned(),
            level: 1,
            count: 2,
        };
        LeveledLists::from_rows(vec![LeveledItemRow {
            form_key: TOOL_LIST.to_owned(),
            editor_id: None,
            chance_none: 0,
            flags: 0,
            entries: vec![tool(SPANNER), tool(HAMMER)],
        }])
    }

    fn store(entries: Vec<ContainerEntry>, session_seed: u64) -> ContainerStore {
        ContainerStore::new(
            Arc::new(ContainerCatalog::new([container(entries)])),
            Arc::new(tool_list()),
            session_seed,
        )
    }

    fn stacks(inventory: &Inventory) -> Vec<(String, u32)> {
        inventory
            .items
            .iter()
            .map(|stack| (stack.form_key.clone().unwrap(), stack.count))
            .collect()
    }

    fn contents_of(store: &mut ContainerStore, ref_key: &str) -> Vec<(String, u32)> {
        stacks(store.contents(ref_key, CRATE, &items(), LEVEL).unwrap())
    }

    #[test]
    fn concrete_entries_become_stacks_in_record_order() {
        let mut store = store(vec![entry(WRENCH, 5), entry(SPANNER, 1)], 1);

        assert_eq!(
            contents_of(&mut store, CRATE_REF),
            [(WRENCH.to_owned(), 5), (SPANNER.to_owned(), 1)]
        );
    }

    #[test]
    fn a_leveled_entry_adds_one_roll_of_its_list_times_its_count() {
        let mut store = store(vec![entry(TOOL_LIST, 3)], 1);

        let contents = contents_of(&mut store, CRATE_REF);

        assert_eq!(contents.len(), 1);
        let (item, count) = &contents[0];
        assert!(item == SPANNER || item == HAMMER, "{item}");
        assert_eq!(*count, 6);
    }

    #[test]
    fn the_roll_is_fixed_by_the_session_seed_and_the_reference() {
        let rolled = |seed: u64, ref_key: &str| {
            contents_of(&mut store(vec![entry(TOOL_LIST, 1)], seed), ref_key)
        };
        assert_eq!(rolled(7, CRATE_REF), rolled(7, CRATE_REF));
        let outcomes: std::collections::HashSet<_> = (0..32)
            .map(|seed| rolled(seed, CRATE_REF))
            .chain((0..32).map(|index| rolled(7, &format!("0C{index:04X}:Test.esm"))))
            .collect();
        assert_eq!(
            outcomes.len(),
            2,
            "both tools roll for some seed or reference"
        );
    }

    #[test]
    fn an_item_the_catalog_lacks_is_left_out_and_the_rest_kept() {
        let mut store = store(vec![entry(UNKNOWN, 2), entry(WRENCH, 1)], 1);

        assert_eq!(contents_of(&mut store, CRATE_REF), [(WRENCH.to_owned(), 1)]);
    }

    #[test]
    fn a_second_look_returns_the_contents_of_the_first() {
        let mut store = store(vec![entry(TOOL_LIST, 1), entry(WRENCH, 2)], 9);
        let first = contents_of(&mut store, CRATE_REF);
        let (remaining, _) = store
            .without_units(CRATE_REF, store.filled(CRATE_REF).unwrap().items[1].id, 2)
            .unwrap();
        store.commit(CRATE_REF, remaining);

        let second = contents_of(&mut store, CRATE_REF);

        assert_eq!(second, first[..1]);
    }

    #[test]
    fn a_base_without_a_record_fills_nothing() {
        let mut store = store(vec![entry(WRENCH, 1)], 1);

        let error = store
            .contents(CRATE_REF, UNKNOWN, &items(), LEVEL)
            .unwrap_err();

        assert_eq!(error, ContainerFillError::UnknownBase(UNKNOWN.to_owned()));
        assert!(store.filled(CRATE_REF).is_none());
    }

    #[test]
    fn taking_units_from_a_container_not_looked_into_is_refused() {
        let store = store(vec![entry(WRENCH, 1)], 1);

        assert_eq!(
            store.without_units(CRATE_REF, ItemId(0), 1).unwrap_err(),
            ContainerTakeError::NotFilled(CRATE_REF.to_owned())
        );
    }
}
