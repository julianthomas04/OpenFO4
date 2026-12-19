//! What placed containers hold. The records come from the `containers` table at startup; each
//! placed reference gets its own inventory the first time it is looked into, rolled from its
//! record and kept for the session, also across cell unloads.

use std::collections::HashMap;
use std::sync::Arc;

use crate::leveled_items::{ItemStack, LeveledLists, resolve_stacks};
use crate::random::{SplitMix64, roll_seed};
use crate::utils::warn_once;

use super::container_overrides::ContainerOverrides;
use super::inventory::{Inventory, InventoryError, InventoryItem, ItemId, RemoveError};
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
    pub entries: Vec<ContainerEntry>,
    /// The sound descriptors the container plays when it opens and when it closes.
    pub open_sound: Option<String>,
    pub close_sound: Option<String>,
    /// The sound descriptor the container plays when everything in it is taken at once.
    pub take_all_sound: Option<String>,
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

    /// Every open, close and take-all sound the records name.
    pub fn sounds(&self) -> impl Iterator<Item = &str> {
        self.containers
            .values()
            .flat_map(|definition| {
                [
                    &definition.open_sound,
                    &definition.close_sound,
                    &definition.take_all_sound,
                ]
            })
            .flatten()
            .map(String::as_str)
    }

    pub(crate) fn len(&self) -> usize {
        self.containers.len()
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

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContainerStoreError {
    #[error("container {0} has not been looked into")]
    NotFilled(String),
    #[error(transparent)]
    Inventory(#[from] InventoryError),
}

/// The contents of every placed container looked into this session, by reference key.
#[derive(Debug, Default)]
pub struct ContainerStore {
    catalog: Arc<ContainerCatalog>,
    lists: Arc<LeveledLists>,
    /// Fixes every roll of the session: the same reference holds the same contents however often
    /// and in whatever order containers are looked into.
    session_seed: u64,
    /// Entries a reference is filled from instead of its record's (the dev switch
    /// [`super::container_overrides::ENV_VAR`]).
    overrides: ContainerOverrides,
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
            overrides: ContainerOverrides::new(),
            inventories: HashMap::new(),
        }
    }

    /// The store with `overrides` filling the references they name instead of their records.
    #[must_use]
    pub fn with_overrides(self, overrides: ContainerOverrides) -> Self {
        Self { overrides, ..self }
    }

    /// The contents of the placed reference `ref_key` of the container record `base`, filled the
    /// first time it is asked for (from its override's entries when it has one, logged) and the
    /// same on every later call.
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
            let entries = match self.overrides.get(ref_key) {
                Some(entries) => {
                    tracing::info!(
                        "{}: container {ref_key} is filled with {} entries instead of its record's",
                        super::container_overrides::ENV_VAR,
                        entries.len()
                    );
                    entries
                }
                None => &definition.entries,
            };
            let inventory = fill(
                ref_key,
                definition,
                entries,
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

    /// The contents of `ref_key` without `count` units of the stack `item`, and that stack as it
    /// was, which must have an item record; the store is unchanged until [`commit`](Self::commit).
    pub(super) fn without_units(
        &self,
        ref_key: &str,
        item: ItemId,
        count: u32,
    ) -> Result<(Inventory, InventoryItem), ContainerTakeError> {
        let inventory = self
            .inventories
            .get(ref_key)
            .ok_or_else(|| ContainerTakeError::NotFilled(ref_key.to_owned()))?;
        let stack = inventory
            .item(item)
            .ok_or(RemoveError::MissingStack(item))?
            .clone();
        if stack.form_key.is_none() {
            return Err(ContainerTakeError::NoRecord);
        }
        let mut remaining = inventory.clone();
        remaining.remove_units(item, count)?;
        Ok((remaining, stack))
    }

    /// The contents of `ref_key` with `count` units moved out of `stack` added as
    /// [`Inventory::add_moved`] adds them; the store is unchanged until [`commit`](Self::commit).
    pub(super) fn with_units(
        &self,
        ref_key: &str,
        stack: &InventoryItem,
        count: u32,
    ) -> Result<Inventory, ContainerStoreError> {
        let mut contents = self
            .inventories
            .get(ref_key)
            .ok_or_else(|| ContainerStoreError::NotFilled(ref_key.to_owned()))?
            .clone();
        contents.add_moved(stack, count)?;
        Ok(contents)
    }

    #[cfg(test)]
    pub(super) fn inventories_mut(&mut self, ref_key: &str) -> &mut Inventory {
        self.inventories
            .get_mut(ref_key)
            .expect("the container was looked into")
    }

    pub(super) fn commit(&mut self, ref_key: &str, contents: Inventory) {
        self.inventories.insert(ref_key.to_owned(), contents);
    }
}

/// Rolls the contents of one placed container of the record `definition` from `entries`: a
/// concrete entry becomes a stack, a leveled entry adds every stack [`resolve_stacks`] rolls for it
/// with the reference's seed (its rules and assumptions are documented there). Stacks of the same
/// item merge. An item the catalog lacks and a list that does not resolve are left out, each
/// logged once; the rest stays.
fn fill(
    ref_key: &str,
    definition: &ContainerDefinition,
    entries: &[ContainerEntry],
    lists: &LeveledLists,
    items: &PipBoyCatalog,
    player_level: u32,
    session_seed: u64,
) -> Inventory {
    let mut rng = SplitMix64::new(roll_seed(session_seed, refr_entity_id(ref_key).0));
    let mut inventory = Inventory::default();
    let is_item = |key: &str| items.item(key).is_some();
    for entry in entries {
        let stacks = if lists.get(&entry.item).is_some() {
            match resolve_stacks(
                lists,
                &is_item,
                &entry.item,
                entry.count,
                player_level,
                &mut rng,
            ) {
                Ok(stacks) => stacks,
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
            vec![ItemStack {
                base: entry.item.clone(),
                count: entry.count,
            }]
        };
        for stack in stacks {
            add_stack(&mut inventory, ref_key, definition, items, stack);
        }
    }
    inventory
}

fn add_stack(
    inventory: &mut Inventory,
    ref_key: &str,
    definition: &ContainerDefinition,
    items: &PipBoyCatalog,
    stack: ItemStack,
) {
    let ItemStack { base, count } = stack;
    let Some(item_definition) = items.item(&base) else {
        warn_once(&format!("container-item:{base}"), || {
            format!(
                "container {}: item {base} has no catalog entry and is left out",
                definition.form_key
            )
        });
        return;
    };
    if let Err(error) = inventory.add_units(item_definition, count) {
        tracing::warn!("container {ref_key}: {count} units of {base} are left out: {error}");
    }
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
    use crate::sim::pipboy::character::STARTING_LEVEL;
    use crate::sim::pipboy::test_support::definition;

    const BIN: &str = "0C0001:Test.esm";
    const BIN_REF: &str = "0C0F01:Test.esm";
    const GIZMO: &str = "0AA001:Test.esm";
    const SPROCKET: &str = "0AA002:Test.esm";
    const COIL: &str = "0AA003:Test.esm";
    const UNKNOWN: &str = "0AA0FF:Test.esm";
    const PART_LIST: &str = "0B0001:Test.esm";
    const NEVER_LIST: &str = "0B0002:Test.esm";
    const CYCLE_LIST: &str = "0B0003:Test.esm";
    const LEVEL: u32 = 1;
    const USE_ALL: u8 = 4;

    fn items() -> PipBoyCatalog {
        PipBoyCatalog {
            items: vec![
                definition(GIZMO, "Flux Gizmo"),
                definition(SPROCKET, "Quill Sprocket"),
                definition(COIL, "Zeta Coil"),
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
            form_key: BIN.to_owned(),
            editor_id: Some("TestBin".to_owned()),
            name: Some("Test Bin".to_owned()),
            entries,
            open_sound: None,
            close_sound: None,
            take_all_sound: None,
        }
    }

    /// `PART_LIST` rolls one of two parts with even chances, two units per roll; `NEVER_LIST`
    /// always rolls its chance none; `CYCLE_LIST` contains itself.
    fn part_list() -> LeveledLists {
        let part = |target: &str| LeveledEntryRow {
            target: target.to_owned(),
            level: 1,
            count: 2,
            chance_none: 0,
        };
        let list = |form_key: &str, chance_none, entries| LeveledItemRow {
            form_key: form_key.to_owned(),
            editor_id: None,
            chance_none,
            flags: 0,
            entries,
            chance_none_global: None,
            max_count: None,
        };
        LeveledLists::from_rows(vec![
            list(PART_LIST, 0, vec![part(SPROCKET), part(COIL)]),
            list(NEVER_LIST, 100, vec![part(SPROCKET)]),
            list(CYCLE_LIST, 0, vec![part(CYCLE_LIST)]),
        ])
    }

    fn store(entries: Vec<ContainerEntry>, session_seed: u64) -> ContainerStore {
        ContainerStore::new(
            Arc::new(ContainerCatalog::new([container(entries)])),
            Arc::new(part_list()),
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
        stacks(store.contents(ref_key, BIN, &items(), LEVEL).unwrap())
    }

    #[test]
    fn concrete_entries_become_stacks_in_record_order() {
        let mut store = store(vec![entry(GIZMO, 5), entry(SPROCKET, 1)], 1);

        assert_eq!(
            contents_of(&mut store, BIN_REF),
            [(GIZMO.to_owned(), 5), (SPROCKET.to_owned(), 1)]
        );
    }

    #[test]
    fn a_leveled_entry_adds_one_roll_of_its_list_times_its_count() {
        let mut store = store(vec![entry(PART_LIST, 3)], 1);

        let contents = contents_of(&mut store, BIN_REF);

        assert_eq!(contents.len(), 1);
        let (item, count) = &contents[0];
        assert!(item == SPROCKET || item == COIL, "{item}");
        assert_eq!(*count, 6);
    }

    #[test]
    fn the_roll_is_fixed_by_the_session_seed_and_the_reference_and_follows_each() {
        let rolled = |seed: u64, ref_key: &str| {
            contents_of(&mut store(vec![entry(PART_LIST, 1)], seed), ref_key)
        };
        assert_eq!(rolled(7, BIN_REF), rolled(7, BIN_REF));

        let by_seed: std::collections::HashSet<_> =
            (0..32).map(|seed| rolled(seed, BIN_REF)).collect();
        let by_reference: std::collections::HashSet<_> = (0..32)
            .map(|index| rolled(7, &format!("0C{index:04X}:Test.esm")))
            .collect();

        assert_eq!(by_seed.len(), 2, "the session seed changes the roll");
        assert_eq!(by_reference.len(), 2, "the reference changes the roll");
    }

    #[test]
    fn a_list_that_rolls_nothing_adds_nothing_and_the_other_entries_stay() {
        let mut store = store(vec![entry(NEVER_LIST, 3), entry(GIZMO, 1)], 1);

        assert_eq!(contents_of(&mut store, BIN_REF), [(GIZMO.to_owned(), 1)]);
    }

    #[test]
    fn a_list_that_does_not_resolve_is_left_out_and_the_other_entries_stay() {
        let mut store = store(vec![entry(CYCLE_LIST, 1), entry(GIZMO, 2)], 1);

        assert_eq!(contents_of(&mut store, BIN_REF), [(GIZMO.to_owned(), 2)]);
    }

    #[test]
    fn an_item_the_catalog_lacks_is_left_out_and_the_rest_kept() {
        let mut store = store(vec![entry(UNKNOWN, 2), entry(GIZMO, 1)], 1);

        assert_eq!(contents_of(&mut store, BIN_REF), [(GIZMO.to_owned(), 1)]);
    }

    #[test]
    fn a_second_look_returns_the_contents_of_the_first() {
        let mut store = store(vec![entry(PART_LIST, 1), entry(GIZMO, 2)], 9);
        let first = contents_of(&mut store, BIN_REF);
        let (remaining, _) = store
            .without_units(BIN_REF, store.filled(BIN_REF).unwrap().items[1].id, 2)
            .unwrap();
        store.commit(BIN_REF, remaining);

        let second = contents_of(&mut store, BIN_REF);

        assert_eq!(second, first[..1]);
    }

    #[test]
    fn a_use_all_list_adds_every_entry_and_the_same_item_from_two_entries_merges() {
        let lists = LeveledLists::from_rows(vec![LeveledItemRow {
            form_key: PART_LIST.to_owned(),
            editor_id: None,
            chance_none: 0,
            flags: USE_ALL,
            chance_none_global: None,
            max_count: None,
            entries: vec![
                LeveledEntryRow {
                    target: SPROCKET.to_owned(),
                    level: 1,
                    count: 2,
                    chance_none: 0,
                },
                LeveledEntryRow {
                    target: COIL.to_owned(),
                    level: 1,
                    count: 1,
                    chance_none: 0,
                },
                LeveledEntryRow {
                    target: SPROCKET.to_owned(),
                    level: 1,
                    count: 3,
                    chance_none: 0,
                },
            ],
        }]);
        let mut store = ContainerStore::new(
            Arc::new(ContainerCatalog::new([container(vec![entry(
                PART_LIST, 2,
            )])])),
            Arc::new(lists),
            1,
        );

        assert_eq!(
            contents_of(&mut store, BIN_REF),
            [(SPROCKET.to_owned(), 10), (COIL.to_owned(), 2)]
        );
    }

    /// The installed records of the pre-war safe and the cigarette machine, filled at the starting
    /// level under many session seeds. The safe's list `Container_Loot_Safe_Prewar` is "use all"
    /// with six entries of level 1; at level 1 four of them can add something, and its pre-war
    /// money list (also "use all", 5 + 3 + 4 + 5 + 6 + 7) adds 30 every time, plus 5 when the
    /// valuables list picks money. The machine's list has three entries of the same item (2, 3
    /// and 4); its other entry has a chance none of 100.
    #[test]
    #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
    fn the_installed_safe_and_cigarette_machine_fill_by_the_use_all_rules() {
        const SAFE: &str = "08CD00:Fallout4.esm";
        const SAFE_LIST: &str = "06D4AF:Fallout4.esm";
        const PREWAR_MONEY: &str = "059B02:Fallout4.esm";
        const MACHINE: &str = "017C0D:Fallout4.esm";
        const CIGARETTES: &str = "05821A:Fallout4.esm";
        let db = crate::assets::db::test_support::installed_database();
        let catalog = crate::assets::container_catalog::build_container_catalog(
            &db.get_containers().unwrap(),
        );
        let lists = LeveledLists::from_rows(db.get_leveled_items().unwrap());
        let items = crate::assets::pipboy_catalog::load_pipboy_catalog(&db).unwrap();
        let safe_list = lists.get(SAFE_LIST).unwrap();
        assert!(safe_list.flags.use_all);
        assert_eq!(safe_list.entries.len(), 6);
        assert!(safe_list.entries.iter().all(|entry| entry.level == 1));
        let mut store = ContainerStore::new(Arc::new(catalog), Arc::new(lists), 0);

        for seed in 0..32_u64 {
            store.session_seed = seed;
            store.inventories.clear();
            let machine = stacks(
                store
                    .contents(BIN_REF, MACHINE, &items, STARTING_LEVEL)
                    .unwrap(),
            );
            assert_eq!(machine, [(CIGARETTES.to_owned(), 9)], "seed {seed}");
            store.inventories.clear();
            let safe = stacks(
                store
                    .contents(BIN_REF, SAFE, &items, STARTING_LEVEL)
                    .unwrap(),
            );
            let money = safe
                .iter()
                .find(|(item, _)| item == PREWAR_MONEY)
                .map(|(_, count)| *count);
            assert!(matches!(money, Some(30 | 35)), "seed {seed}: {safe:?}");
            assert!(safe.len() >= 3, "seed {seed}: {safe:?}");
        }
    }

    #[test]
    fn an_override_fills_its_reference_instead_of_the_record_and_leaves_others_alone() {
        const OTHER_REF: &str = "0C0F02:Test.esm";
        let overrides = ContainerOverrides::from([
            (BIN_REF.to_owned(), vec![entry(COIL, 7), entry(SPROCKET, 2)]),
            ("0C0F03:Test.esm".to_owned(), Vec::new()),
        ]);
        let mut store = store(vec![entry(GIZMO, 1)], 1).with_overrides(overrides);

        assert_eq!(
            contents_of(&mut store, BIN_REF),
            [(COIL.to_owned(), 7), (SPROCKET.to_owned(), 2)]
        );
        assert_eq!(contents_of(&mut store, "0C0F03:Test.esm"), []);
        assert_eq!(contents_of(&mut store, OTHER_REF), [(GIZMO.to_owned(), 1)]);
    }

    #[test]
    fn a_base_without_a_record_fills_nothing() {
        let mut store = store(vec![entry(GIZMO, 1)], 1);

        let error = store
            .contents(BIN_REF, UNKNOWN, &items(), LEVEL)
            .unwrap_err();

        assert_eq!(error, ContainerFillError::UnknownBase(UNKNOWN.to_owned()));
        assert!(store.filled(BIN_REF).is_none());
    }

    #[test]
    fn taking_units_from_a_container_not_looked_into_is_refused() {
        let store = store(vec![entry(GIZMO, 1)], 1);

        assert_eq!(
            store.without_units(BIN_REF, ItemId(0), 1).unwrap_err(),
            ContainerTakeError::NotFilled(BIN_REF.to_owned())
        );
    }
}
