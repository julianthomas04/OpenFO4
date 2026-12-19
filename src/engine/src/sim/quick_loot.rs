//! The quick-loot list at the crosshair: which placed container the player looks into, the
//! order of its rows, the selected stack, moving the selection and the take from it. Rendering
//! names the aimed container once per aim change and draws from [`QuickLootSnapshot`]; the
//! contents live in the container store, whose order the transfer screen sorts on its own.

use std::cmp::{Ordering, Reverse};

use super::containers::ContainerTakeError;
use super::inventory::{InventoryCategory, InventoryItem, ItemId};
use super::pipboy::CAPS_FORM_KEY;
use super::{InventoryEvent, SimWorld};
use crate::utils::warn_once;

/// A placed container under the crosshair: its reference and its base record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AimedContainer {
    pub ref_key: String,
    pub base: String,
    /// Taking from it is stealing: its owner is not the player. Wording and colour only; no
    /// owner reacts and no crime is recorded.
    pub stealing: bool,
}

/// The container being looked into.
#[derive(Debug)]
pub(super) struct LookedInto {
    pub(super) ref_key: String,
    /// The container record.
    pub(super) base: String,
    /// The record's name; empty when the record has none.
    pub(super) name: String,
    pub(super) stealing: bool,
    /// The stack the list selects, by its row. Always a row of the contents while there is one.
    selected: usize,
    /// The stack `selected` shows, which keeps the selection on it when the list reorders.
    selected_stack: Option<ItemId>,
}

impl LookedInto {
    fn select_row(&mut self, rows: &[&InventoryItem], row: usize) {
        self.selected = row;
        self.selected_stack = rows.get(row).map(|stack| stack.id);
    }
}

/// The quick-loot state the sim owns.
#[derive(Debug, Default)]
pub(super) struct QuickLoot {
    looked_into: Option<LookedInto>,
    /// Advances with every change the list shows: another container or a take.
    revision: u64,
}

impl QuickLoot {
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Where `stack` stands in the list, lower ranks first. The lists of the original were ordered
/// caps, ammunition, aid, weapons, miscellaneous items (measured in the original: jobs
/// `job2a_short_list` and `cl_quick` showed no stack of a later type above one of an earlier type,
/// counting the caps as their own type; the caps stack, a miscellaneous record, stood first, above
/// ammunition, in the one list that held it, job `job2a_short_list`'s safe frame; the
/// miscellaneous items of these lists all list components, so they are junk here).
///
/// Assumption, unmeasured: apparel stands between weapons and miscellaneous items; miscellaneous
/// items without components, loose mods, and the keys, notes and holotapes the catalogue counts as
/// miscellaneous share the junk's rank, all being miscellaneous records or counted as such.
fn list_rank(stack: &InventoryItem) -> u8 {
    if stack.form_key.as_deref() == Some(CAPS_FORM_KEY) {
        return 0;
    }
    match stack.category {
        InventoryCategory::Ammo => 1,
        InventoryCategory::Aid => 2,
        InventoryCategory::Weapons => 3,
        InventoryCategory::Apparel => 4,
        InventoryCategory::Misc | InventoryCategory::Junk | InventoryCategory::Mods => 5,
    }
}

/// The fewest stacks at which the list is ordered by item name alone, ignoring type. Measured
/// in the original (class b): job `20261214-2051-cl_quick_order2` showed 14 stacks in type order
/// (frames `o2_n14_*`) and 15 stacks in name order (frames `o2_n15_*`); job
/// `20261214-1944-cl_quick_order` showed 16 and 20 stacks in name order (frames `o16_top`, `o20_*`).
/// The game's setting `uQCInventorySortThreshold:Interface` is where the original takes it from;
/// its value cannot be read (the console prints UNKNOWN TYPE), so the comparison's sign and the
/// setting's value are not separable from these frames: only the switch between 14 and 15 is
/// measured. Assumption, unmeasured: that the switch counts stacks and not their content (14 to 15
/// adds one stack, and the content changes with it).
const NAME_ORDER_FROM_STACKS: usize = 15;

/// The stacks of `contents` in the order the list shows them.
///
/// Fewer than [`NAME_ORDER_FROM_STACKS`] stacks: by [`list_rank`], and inside a rank by item
/// value descending, the value of one unit as the record stores it (`InventoryItem::value`, the
/// base value; no modifier applies to it here). Measured in the original (class b): job
/// `20261214-2051-cl_quick_order2` (14 stacks, frames `o2_n14_*`) and job
/// `20261214-2233-cl_within_type` (5 aid stacks, frames `wt_top`, `wt_down_01..05`).
///
/// Known open difference, not fitted: in both jobs the stack 00023736 leads the aid rows although
/// 00023742 has the higher value; the cause is being researched, so this order does not
/// reproduce that one stack's place. Equal values are by item name ascending: measured in the
/// original (class b): job `20261215-0007-cl_tie` (frame `tie_top`), and it fits all 18 tie pairs
/// of jobs `20261214-2051-cl_quick_order2`, `20261214-2233-cl_within_type` and
/// `20261214-2305-cl_aid_lead`; store order is refuted by job `20261214-2051-cl_quick_order2`.
///
/// [`NAME_ORDER_FROM_STACKS`] stacks or more: by item name ascending, ignoring type. Assumption,
/// unmeasured: the comparison is of the name's characters as bytes (the measured names order
/// alike case-insensitively), and stacks with the same name keep store order (no measured list
/// holds two).
fn list_rows(contents: &[InventoryItem]) -> Vec<&InventoryItem> {
    let mut rows: Vec<&InventoryItem> = contents.iter().collect();
    if rows.len() >= NAME_ORDER_FROM_STACKS {
        rows.sort_by(|a, b| by_name(a, b));
    } else {
        rows.sort_by(|a, b| {
            (list_rank(a), Reverse(a.value))
                .cmp(&(list_rank(b), Reverse(b.value)))
                .then_with(|| by_name(a, b))
        });
    }
    rows
}

/// The list's item name order: ascending by the name's characters.
fn by_name(a: &InventoryItem, b: &InventoryItem) -> Ordering {
    a.name.cmp(&b.name)
}

/// What the quick-loot list shows, borrowed from the sim.
#[derive(Clone, Debug)]
pub struct QuickLootSnapshot<'a> {
    /// The reference of the container looked into.
    pub container: &'a str,
    pub name: &'a str,
    /// Taking from the container is stealing: the list shows it in the warning tone.
    pub stealing: bool,
    /// The container's stacks in the list's order.
    pub stacks: Vec<&'a InventoryItem>,
    /// The selected row; meaningful only while `stacks` is not empty.
    pub selected: usize,
    /// Equal revisions show the same list, so a reader rebuilds only when it changes.
    pub revision: u64,
}

/// What a quick-loot take asks of the container's lid. The sim does not know the lid's state: a
/// request for the state the lid is in moves nothing.
///
/// Measured in the original, job `20261214-1215-cl_quick`: a take on a closed drawer opens it and
/// a take on an open one does not move it (so a take asks to open), and the take that empties the
/// container closes it. Measured in job `20261218-1609-cl_lid_lookaway`: losing the list (a look
/// away of 4.8 s or 0.385 s, or walking out of reach) closes a part-looted open drawer, a look that
/// keeps the list (pitch down, 5.16 s) does not, aiming alone never opens one, and the take that
/// empties a closed drawer opens it, holds it and closes it. Unmeasured: a take that leaves
/// stacks, within about 0.3 s of the transfer screen closing, reverses the closing lid back to
/// open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LidMotion {
    Open,
    Close,
    /// The take emptied the container: an open lid closes, a closed one opens and closes again.
    Emptied,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QuickLootTakeError {
    #[error("container {requested} is not the one looked into ({looked_into:?})")]
    NotLookedInto {
        requested: String,
        looked_into: Option<String>,
    },
    #[error("container {0} is empty")]
    Empty(String),
    #[error(transparent)]
    Take(#[from] ContainerTakeError),
}

impl SimWorld {
    /// The placed container under the crosshair, or none; rendering calls it when the aim changes.
    /// The first aim at a container rolls its contents, at the player's level then, and every aim
    /// at another container selects its first stack (assumption, not yet measured in vanilla:
    /// the selection is not kept across looking away). A container whose record is unknown is
    /// logged once and shows no list.
    ///
    /// Returns the container the list looked into before, when the change took it away: its lid
    /// is asked to close (see [`LidMotion`]).
    pub fn set_aimed_container(&mut self, aimed: Option<AimedContainer>) -> Option<String> {
        let current = self
            .quick_loot
            .looked_into
            .as_ref()
            .map(|looked_into| looked_into.ref_key.as_str());
        if current == aimed.as_ref().map(|aimed| aimed.ref_key.as_str()) {
            return None;
        }
        let left = self
            .quick_loot
            .looked_into
            .take()
            .map(|looked_into| looked_into.ref_key);
        self.quick_loot.looked_into = aimed.and_then(|aimed| self.look_into(aimed));
        self.quick_loot.changed();
        left
    }

    fn look_into(&mut self, aimed: AimedContainer) -> Option<LookedInto> {
        let level = self.pipboy.character.progression.level;
        if let Err(error) =
            self.containers
                .contents(&aimed.ref_key, &aimed.base, &self.pipboy.catalog, level)
        {
            warn_once(&format!("container-contents:{}", aimed.ref_key), || {
                format!("container {} shows no contents: {error}", aimed.ref_key)
            });
            return None;
        }
        let name = self.container_name(&aimed.base).map_or_else(
            || {
                warn_once(&format!("container-name:{}", aimed.ref_key), || {
                    format!(
                        "container {} has no name in record {}; its list has an empty header",
                        aimed.ref_key, aimed.base
                    )
                });
                String::new()
            },
            str::to_owned,
        );
        let selected_stack = self
            .containers
            .filled(&aimed.ref_key)
            .and_then(|contents| list_rows(&contents.items).first().map(|stack| stack.id));
        Some(LookedInto {
            ref_key: aimed.ref_key,
            base: aimed.base,
            name,
            stealing: aimed.stealing,
            selected: 0,
            selected_stack,
        })
    }

    /// The name of the container record `base`, `None` when the record is unknown or unnamed.
    pub fn container_name(&self, base: &str) -> Option<&str> {
        self.containers.record(base)?.name.as_deref()
    }

    /// The container looked into, if any.
    pub(super) fn looked_into(&self) -> Option<&LookedInto> {
        self.quick_loot.looked_into.as_ref()
    }

    /// Whether [`Self::quick_loot`] shows a list, without building it.
    pub fn quick_loot_shown(&self) -> bool {
        self.quick_loot
            .looked_into
            .as_ref()
            .is_some_and(|looked_into| self.containers.filled(&looked_into.ref_key).is_some())
    }

    /// The list of the container looked into, if any.
    pub fn quick_loot(&self) -> Option<QuickLootSnapshot<'_>> {
        let looked_into = self.quick_loot.looked_into.as_ref()?;
        let contents = self.containers.filled(&looked_into.ref_key)?;
        Some(QuickLootSnapshot {
            container: &looked_into.ref_key,
            name: &looked_into.name,
            stealing: looked_into.stealing,
            stacks: list_rows(&contents.items),
            selected: looked_into.selected,
            revision: self.quick_loot.revision,
        })
    }

    /// Moves the selection of the list looked into `step` stacks down (negative: up), stopping at
    /// the first and the last stack; true when it moved. Assumption, unmeasured: the stop at both
    /// ends; the original was never scrolled past either end (job `cl_quick` saw no wrap inside a
    /// list of 12).
    pub fn move_quick_loot_selection(&mut self, step: i32) -> bool {
        let Some(looked_into) = self.quick_loot.looked_into.as_mut() else {
            return false;
        };
        let Some(contents) = self.containers.filled(&looked_into.ref_key) else {
            return false;
        };
        let rows = list_rows(&contents.items);
        let Some(last) = rows.len().checked_sub(1) else {
            return false;
        };
        let target = looked_into
            .selected
            .saturating_add_signed(step as isize)
            .min(last);
        if target == looked_into.selected {
            return false;
        }
        looked_into.select_row(&rows, target);
        self.quick_loot.changed();
        true
    }

    /// The player takes the selected stack of the container `ref_key`, which must be the one
    /// looked into: the units join the inventory as a pickup does, with its event, and the
    /// selection follows the list (see [`Self::container_contents_changed`]). On `Err` nothing
    /// changed. On `Ok` the container's lid is asked to open, or told that the take emptied the
    /// container.
    ///
    /// A take moves the whole stack (measured in the original, job `cl_quick`: a tap and a 1.2 s
    /// hold of E each took a stack of 5 whole).
    pub fn take_selected(&mut self, ref_key: &str) -> Result<LidMotion, QuickLootTakeError> {
        let looked_into = self
            .quick_loot
            .looked_into
            .as_ref()
            .filter(|looked_into| looked_into.ref_key == ref_key)
            .ok_or_else(|| QuickLootTakeError::NotLookedInto {
                requested: ref_key.to_owned(),
                looked_into: self
                    .quick_loot
                    .looked_into
                    .as_ref()
                    .map(|looked_into| looked_into.ref_key.clone()),
            })?;
        let selected = looked_into.selected;
        let contents = self
            .containers
            .filled(ref_key)
            .ok_or_else(|| ContainerTakeError::NotFilled(ref_key.to_owned()))?;
        let stack = *list_rows(&contents.items)
            .get(selected)
            .ok_or_else(|| QuickLootTakeError::Empty(ref_key.to_owned()))?;
        let (item, count) = (stack.id, stack.count);
        self.take_stack(ref_key, item, count)?;
        let emptied = self
            .containers
            .filled(ref_key)
            .is_none_or(|contents| contents.items.is_empty());
        Ok(if emptied {
            LidMotion::Emptied
        } else {
            LidMotion::Open
        })
    }

    /// Moves `count` units of the stack `item` out of the container `ref_key` into what the
    /// player holds, as a pickup does, with its event; the list looked into follows (see
    /// [`Self::container_contents_changed`]). On `Err` nothing changed.
    pub(super) fn take_stack(
        &mut self,
        ref_key: &str,
        item: ItemId,
        count: u32,
    ) -> Result<(), ContainerTakeError> {
        self.take_stack_as(ref_key, item, count, |form_key, count| {
            InventoryEvent::Added { form_key, count }
        })
    }

    /// [`Self::take_stack`] with the event `event` makes of the record and the count.
    pub(super) fn take_stack_as(
        &mut self,
        ref_key: &str,
        item: ItemId,
        count: u32,
        event: impl FnOnce(String, u32) -> InventoryEvent,
    ) -> Result<(), ContainerTakeError> {
        let (remaining, stack) = self.containers.without_units(ref_key, item, count)?;
        self.grant_moved(&stack, count)?;
        let form_key = stack.form_key.unwrap_or_default();
        self.containers.commit(ref_key, remaining);
        self.inventory_events.push(event(form_key, count));
        self.container_contents_changed(ref_key);
        Ok(())
    }

    /// The contents of `ref_key` changed: when it is the container looked into, its selection stays
    /// on the stack it showed, wherever the list now puts that stack, and the list shows anew.
    /// Assumption, unmeasured (vanilla not measured): when that stack is gone, the selection moves
    /// to the row it held, or to the last row when the list is shorter.
    pub(super) fn container_contents_changed(&mut self, ref_key: &str) {
        let rows = match self.containers.filled(ref_key) {
            Some(contents) => list_rows(&contents.items),
            None => Vec::new(),
        };
        let Some(looked_into) = self
            .quick_loot
            .looked_into
            .as_mut()
            .filter(|looked_into| looked_into.ref_key == ref_key)
        else {
            return;
        };
        let row = looked_into
            .selected_stack
            .and_then(|id| rows.iter().position(|stack| stack.id == id))
            .unwrap_or_else(|| looked_into.selected.min(rows.len().saturating_sub(1)));
        looked_into.select_row(&rows, row);
        self.quick_loot.changed();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::containers::{
        ContainerCatalog, ContainerDefinition, ContainerEntry, ContainerStore,
    };
    use crate::sim::inventory::ItemDefinition;
    use crate::sim::inventory_event::ItemGrantError;
    use crate::sim::pipboy::test_support::definition;
    use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyCatalog};
    use crate::sim::test_world::world_with;

    const BIN: &str = "0C1001:Test.esm";
    const BIN_REF: &str = "0C1F01:Test.esm";
    const OTHER_BIN_REF: &str = "0C1F02:Test.esm";
    const UNKNOWN_BASE: &str = "0C10FF:Test.esm";
    const GIZMO: &str = "0AB001:Test.esm";
    const SPROCKET: &str = "0AB002:Test.esm";
    const WIDGET: &str = "0AB003:Test.esm";

    fn aimed(ref_key: &str, base: &str) -> AimedContainer {
        AimedContainer {
            ref_key: ref_key.to_owned(),
            base: base.to_owned(),
            stealing: false,
        }
    }

    /// A world whose test bin holds 4 gizmos and 1 sprocket, both miscellaneous, not yet aimed
    /// at.
    fn world_with_bin() -> SimWorld {
        world_with_stocked_bin(&[
            (GIZMO, "Flux Gizmo", InventoryCategory::Misc, 4),
            (SPROCKET, "Quill Sprocket", InventoryCategory::Misc, 1),
        ])
    }

    /// A world whose test bin holds `stock` (record, name, category, count), in this store order,
    /// not yet aimed at.
    fn world_with_stocked_bin(stock: &[(&str, &str, InventoryCategory, u32)]) -> SimWorld {
        let valued: Vec<_> = stock
            .iter()
            .map(|&(form_key, name, category, count)| {
                (
                    form_key,
                    name,
                    category,
                    count,
                    definition(form_key, name).value,
                )
            })
            .collect();
        world_with_valued_bin(&valued)
    }

    /// [`world_with_stocked_bin`] with the value of one unit of each stack as a fifth field.
    fn world_with_valued_bin(stock: &[(&str, &str, InventoryCategory, u32, u32)]) -> SimWorld {
        let mut sim = world_with(&[]);
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: stock
                    .iter()
                    .map(|&(form_key, name, category, _, value)| ItemDefinition {
                        category,
                        value,
                        ..definition(form_key, name)
                    })
                    .collect(),
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::Authored,
        );
        install_bin(
            &mut sim,
            stock.iter().map(|&(item, _, _, count, _)| (item, count)),
        );
        sim
    }

    /// Installs the test bin holding `entries` (record, count) in this store order.
    fn install_bin<'a>(sim: &mut SimWorld, entries: impl Iterator<Item = (&'a str, u32)>) {
        let bin = ContainerDefinition {
            form_key: BIN.to_owned(),
            editor_id: None,
            name: Some("Test Bin".to_owned()),
            entries: entries
                .map(|(item, count)| ContainerEntry {
                    item: item.to_owned(),
                    count,
                })
                .collect(),
            open_sound: None,
            close_sound: None,
            take_all_sound: None,
        };
        sim.install_containers(ContainerStore::new(
            Arc::new(ContainerCatalog::new([bin])),
            Arc::default(),
            1,
        ));
    }

    /// The form keys of the stacks the list shows, in its order, after aiming at the test bin.
    fn listed_keys(mut sim: SimWorld) -> Vec<String> {
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim.quick_loot()
            .expect("a container is looked into")
            .stacks
            .iter()
            .map(|stack| stack.form_key.clone().expect("a stack of a record"))
            .collect()
    }

    /// A world looking into a bin of three stacks, so a selection has room to move both ways.
    pub(crate) fn world_looking_into_three_stack_bin() -> SimWorld {
        let mut sim = world_with_stocked_bin(&[
            (GIZMO, "Flux Gizmo", InventoryCategory::Misc, 4),
            (SPROCKET, "Quill Sprocket", InventoryCategory::Misc, 1),
            (WIDGET, "Brass Widget", InventoryCategory::Misc, 2),
        ]);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim
    }

    pub(crate) fn world_looking_into_bin() -> SimWorld {
        let mut sim = world_with_bin();
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim
    }

    #[test]
    fn losing_the_list_names_the_container_it_looked_into() {
        let mut looked_away = world_looking_into_bin();
        let mut turned_to_another = world_looking_into_bin();

        let away = looked_away.set_aimed_container(None);
        let other = turned_to_another.set_aimed_container(Some(aimed(OTHER_BIN_REF, BIN)));

        assert_eq!(away.as_deref(), Some(BIN_REF));
        assert_eq!(other.as_deref(), Some(BIN_REF));
    }

    #[test]
    fn keeping_or_gaining_a_list_names_no_container() {
        let mut sim = world_with_bin();

        let gained = sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        let kept = sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim.set_aimed_container(None);
        let regained = sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        assert_eq!(gained, None);
        assert_eq!(kept, None);
        assert_eq!(regained, None);
    }

    #[test]
    fn a_list_shows_whether_taking_from_its_container_is_stealing() {
        for stealing in [false, true] {
            let mut sim = world_with_bin();
            sim.set_aimed_container(Some(AimedContainer {
                stealing,
                ..aimed(BIN_REF, BIN)
            }));

            assert_eq!(sim.quick_loot().unwrap().stealing, stealing);
        }
    }

    fn listed(sim: &SimWorld) -> Vec<(String, u32)> {
        sim.quick_loot()
            .expect("a container is looked into")
            .stacks
            .iter()
            .map(|stack| (stack.name.clone(), stack.count))
            .collect()
    }

    fn held(sim: &SimWorld) -> Vec<(String, u32)> {
        sim.pipboy_snapshot()
            .model
            .inventory
            .items
            .iter()
            .map(|stack| (stack.name.clone(), stack.count))
            .collect()
    }

    fn revision(sim: &SimWorld) -> Option<u64> {
        sim.quick_loot().map(|list| list.revision)
    }

    #[test]
    fn aiming_at_a_container_lists_its_name_and_contents_with_the_first_stack_selected() {
        let sim = world_looking_into_bin();

        let list = sim.quick_loot().unwrap();

        assert_eq!(list.name, "Test Bin");
        assert_eq!(list.selected, 0);
        assert_eq!(
            listed(&sim),
            [
                ("Flux Gizmo".to_owned(), 4),
                ("Quill Sprocket".to_owned(), 1)
            ]
        );
    }

    /// One stack of each type in a store order that puts every type after the ones it follows in
    /// the list.
    const MIXED_STOCK: [(&str, &str, InventoryCategory, u32); 7] = [
        ("0AB011:Test.esm", "Spanner", InventoryCategory::Misc, 1),
        ("0AB012:Test.esm", "Junk Spring", InventoryCategory::Junk, 1),
        ("0AB013:Test.esm", "Coat", InventoryCategory::Apparel, 1),
        ("0AB014:Test.esm", "Blaster", InventoryCategory::Weapons, 1),
        ("0AB015:Test.esm", "Tonic", InventoryCategory::Aid, 1),
        ("0AB016:Test.esm", "Pellet", InventoryCategory::Ammo, 3),
        ("0AB017:Test.esm", "Mod Barrel", InventoryCategory::Mods, 1),
    ];

    const RAD_X: &str = "024057:Test.esm";
    const BERRY_MENTATS: &str = "0518BB:Test.esm";
    const NUKA_COLA: &str = "04835D:Test.esm";
    const RAD_AWAY: &str = "023742:Test.esm";

    /// The four aid stacks of job `20261214-2233-cl_within_type` whose measured order is by value
    /// descending, with the values the records carry, in a store order that is not that order.
    fn aid_stock() -> [(&'static str, &'static str, InventoryCategory, u32, u32); 4] {
        [
            (NUKA_COLA, "a", InventoryCategory::Aid, 1, 20),
            (BERRY_MENTATS, "b", InventoryCategory::Aid, 1, 60),
            (RAD_AWAY, "c", InventoryCategory::Aid, 1, 80),
            (RAD_X, "d", InventoryCategory::Aid, 1, 40),
        ]
    }

    #[test]
    fn aid_stacks_list_by_value_descending() {
        let keys = listed_keys(world_with_valued_bin(&aid_stock()));

        assert_eq!(keys, [RAD_AWAY, BERRY_MENTATS, RAD_X, NUKA_COLA]);
    }

    #[test]
    fn value_orders_inside_a_type_only_and_the_type_still_comes_first() {
        let keys = listed_keys(world_with_valued_bin(&[
            (
                "0AB021:Test.esm",
                "cheap junk",
                InventoryCategory::Junk,
                1,
                1,
            ),
            (
                "0AB022:Test.esm",
                "dear junk",
                InventoryCategory::Junk,
                1,
                90,
            ),
            (
                "0AB023:Test.esm",
                "cheap ammo",
                InventoryCategory::Ammo,
                1,
                1,
            ),
        ]));

        assert_eq!(
            keys,
            ["0AB023:Test.esm", "0AB022:Test.esm", "0AB021:Test.esm"]
        );
    }

    /// Job `20261215-0007-cl_tie` (frame `tie_top`) lists five stacks of value 1 of one type by
    /// item name ascending. The names here are invented in that name order, stored in reverse.
    #[test]
    fn stacks_of_equal_value_inside_a_type_list_by_name_ascending() {
        let keys = listed_keys(world_with_valued_bin(&[
            ("000AEC63:Test.esm", "Elm", InventoryCategory::Aid, 1, 1),
            ("00106D99:Test.esm", "Dogwood", InventoryCategory::Aid, 1, 1),
            ("0001F92F:Test.esm", "Cedar", InventoryCategory::Aid, 1, 1),
            ("0001F908:Test.esm", "Birch", InventoryCategory::Aid, 1, 1),
            ("0004D1F5:Test.esm", "Ash", InventoryCategory::Aid, 1, 1),
        ]));

        assert_eq!(
            keys,
            [
                "0004D1F5:Test.esm",
                "0001F908:Test.esm",
                "0001F92F:Test.esm",
                "00106D99:Test.esm",
                "000AEC63:Test.esm"
            ]
        );
    }

    /// Job `20261214-2051-cl_quick_order2`'s 14-stack list, from the installed records, stored in
    /// reverse of the measured order, compared by (type, value, name) of each row. Left out: the
    /// stacks 00023736 and 00023742 (00023736 leads the aid rows against value order, an open
    /// difference).
    #[test]
    #[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR or OPENFO4_DB)"]
    fn the_installed_fourteen_stack_list_follows_the_measured_order_by_type_value_and_name() {
        const MEASURED: [&str; 14] = [
            "01F673", "01F66A", "01F276", "04CE87", "023736", "023742", "024057", "04835D",
            "05821E", "060E88", "059B02", "04835A", "01F92F", "059AF8",
        ];
        const OPEN_DIFFERENCE: [&str; 2] = ["023736", "023742"];
        let key = |id: &str| format!("{id}:Fallout4.esm");
        let db = crate::assets::db::test_support::installed_database();
        let catalog = Arc::new(crate::assets::pipboy_catalog::load_pipboy_catalog(&db).unwrap());
        let type_value_and_name = |form_key: &str| {
            let item = catalog.item(form_key).expect("an installed item");
            (item.category, item.value, item.name.clone())
        };
        let mut sim = world_with(&[]);
        sim.set_pipboy_catalog(Arc::clone(&catalog), MarkerDiscoveryStart::Authored);
        let stored: Vec<String> = MEASURED.iter().rev().map(|id| key(id)).collect();
        install_bin(&mut sim, stored.iter().map(|item| (item.as_str(), 1)));

        let keys = listed_keys(sim);

        let compared = |form_keys: Vec<String>| -> Vec<_> {
            form_keys
                .iter()
                .filter(|form_key| !OPEN_DIFFERENCE.iter().any(|id| **form_key == key(id)))
                .map(|form_key| type_value_and_name(form_key))
                .collect()
        };
        assert_eq!(keys.len(), MEASURED.len());
        assert_eq!(
            compared(keys),
            compared(MEASURED.iter().map(|id| key(id)).collect())
        );
    }

    #[test]
    fn the_list_orders_ammunition_aid_weapons_apparel_then_miscellaneous_by_type() {
        let mut sim = world_with_stocked_bin(&MIXED_STOCK);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        let names: Vec<String> = listed(&sim).into_iter().map(|(name, _)| name).collect();

        assert_eq!(
            names,
            [
                "Pellet",
                "Tonic",
                "Blaster",
                "Coat",
                "Junk Spring",
                "Mod Barrel",
                "Spanner"
            ]
        );
    }

    /// A bin of `junk` miscellaneous stacks named "Junk 00", "Junk 01" and so on, in store order,
    /// followed by one ammunition stack named "Zed Pellet", aimed at; its list's names.
    fn names_listed_for(junk: usize) -> Vec<String> {
        let mut stock: Vec<(String, String, InventoryCategory, u32)> = (0..junk)
            .map(|index| {
                (
                    format!("0AB1{index:02}:Test.esm"),
                    format!("Junk {index:02}"),
                    InventoryCategory::Junk,
                    1,
                )
            })
            .collect();
        stock.push((
            "0AB1FF:Test.esm".to_owned(),
            "Zed Pellet".to_owned(),
            InventoryCategory::Ammo,
            3,
        ));
        let borrowed: Vec<(&str, &str, InventoryCategory, u32)> = stock
            .iter()
            .map(|(key, name, category, count)| (key.as_str(), name.as_str(), *category, *count))
            .collect();
        let mut sim = world_with_stocked_bin(&borrowed);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        listed(&sim).into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn a_list_of_fourteen_stacks_is_in_type_order() {
        let names = names_listed_for(NAME_ORDER_FROM_STACKS - 2);

        assert_eq!(names.len(), NAME_ORDER_FROM_STACKS - 1);
        assert_eq!(names[0], "Zed Pellet", "ammunition ahead of junk");
        assert_eq!(names[1], "Junk 00");
    }

    #[test]
    fn a_list_of_fifteen_stacks_is_in_name_order_ignoring_type() {
        let names = names_listed_for(NAME_ORDER_FROM_STACKS - 1);

        assert_eq!(names.len(), NAME_ORDER_FROM_STACKS);
        assert_eq!(names.last().map(String::as_str), Some("Zed Pellet"));
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn a_take_in_a_name_ordered_list_takes_the_selected_row() {
        let mut stock: Vec<(String, String)> = (0..NAME_ORDER_FROM_STACKS)
            .map(|index| {
                (
                    format!("0AB1{index:02}:Test.esm"),
                    format!("Junk {:02}", NAME_ORDER_FROM_STACKS - index),
                )
            })
            .collect();
        stock.sort();
        let borrowed: Vec<(&str, &str, InventoryCategory, u32)> = stock
            .iter()
            .map(|(key, name)| (key.as_str(), name.as_str(), InventoryCategory::Junk, 1))
            .collect();
        let mut sim = world_with_stocked_bin(&borrowed);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        sim.take_selected(BIN_REF).unwrap();

        assert_eq!(held(&sim), [("Junk 01".to_owned(), 1)]);
    }

    /// A take of a stack other than the selected one takes the list from fifteen stacks to
    /// fourteen, which orders it by type: the selection stays on the stack it showed.
    #[test]
    fn a_selection_stays_on_its_stack_when_a_take_elsewhere_reorders_the_list() {
        let mut stock: Vec<(String, String, InventoryCategory, u32)> = (0..NAME_ORDER_FROM_STACKS
            - 1)
            .map(|index| {
                (
                    format!("0AB1{index:02}:Test.esm"),
                    format!("Junk {index:02}"),
                    InventoryCategory::Junk,
                    1,
                )
            })
            .collect();
        stock.push((
            "0AB1FF:Test.esm".to_owned(),
            "Zed Pellet".to_owned(),
            InventoryCategory::Ammo,
            3,
        ));
        let borrowed: Vec<(&str, &str, InventoryCategory, u32)> = stock
            .iter()
            .map(|(key, name, category, count)| (key.as_str(), name.as_str(), *category, *count))
            .collect();
        let mut sim = world_with_stocked_bin(&borrowed);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim.move_quick_loot_selection(NAME_ORDER_FROM_STACKS as i32 - 1);
        let junk_00 = sim
            .quick_loot()
            .unwrap()
            .stacks
            .iter()
            .find(|stack| stack.name == "Junk 00")
            .map(|stack| stack.id)
            .unwrap();

        sim.take_stack(BIN_REF, junk_00, 1).unwrap();

        let list = sim.quick_loot().unwrap();
        assert_eq!(list.stacks.len(), NAME_ORDER_FROM_STACKS - 1);
        assert_eq!(list.stacks[list.selected].name, "Zed Pellet");
    }

    #[test]
    fn the_caps_stack_lists_first_although_it_is_a_miscellaneous_record() {
        let mut sim = world_with_stocked_bin(&[
            ("0AB016:Test.esm", "Pellet", InventoryCategory::Ammo, 3),
            ("0AB011:Test.esm", "Spanner", InventoryCategory::Misc, 1),
            (CAPS_FORM_KEY, "Caps", InventoryCategory::Misc, 12),
        ]);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        let names: Vec<String> = listed(&sim).into_iter().map(|(name, _)| name).collect();

        assert_eq!(names, ["Caps", "Pellet", "Spanner"]);
    }

    #[test]
    fn a_take_takes_the_stack_on_the_selected_row_of_the_list_order() {
        let mut sim = world_with_stocked_bin(&MIXED_STOCK);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        sim.move_quick_loot_selection(1);

        sim.take_selected(BIN_REF).unwrap();

        assert_eq!(held(&sim), [("Tonic".to_owned(), 1)]);
        assert_eq!(
            listed(&sim)[..2],
            [("Pellet".to_owned(), 3), ("Blaster".to_owned(), 1)]
        );
    }

    #[test]
    fn the_same_aim_again_changes_nothing_and_looking_away_ends_the_list() {
        let mut sim = world_looking_into_bin();
        let first = revision(&sim);

        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        assert_eq!(revision(&sim), first);

        sim.set_aimed_container(None);
        assert!(sim.quick_loot().is_none());

        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        assert_ne!(revision(&sim), first, "a new look is a new list");
    }

    #[test]
    fn a_container_without_a_record_shows_no_list() {
        let mut sim = world_with_bin();

        sim.set_aimed_container(Some(aimed(BIN_REF, UNKNOWN_BASE)));

        assert!(sim.quick_loot().is_none());
        assert!(!sim.quick_loot_shown());
    }

    #[test]
    fn a_list_shows_while_a_container_with_a_record_is_looked_into_also_when_empty() {
        let mut sim = world_with_bin();
        assert!(!sim.quick_loot_shown());

        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        assert!(sim.quick_loot_shown());
        sim.take_selected(BIN_REF).unwrap();
        sim.take_selected(BIN_REF).unwrap();
        assert!(
            sim.quick_loot_shown(),
            "an emptied container keeps its list"
        );

        sim.set_aimed_container(None);
        assert!(!sim.quick_loot_shown());
    }

    #[test]
    fn taking_moves_the_whole_selected_stack_to_the_player_with_one_added_event() {
        let mut sim = world_looking_into_bin();
        let before = revision(&sim);

        assert!(sim.take_selected(BIN_REF).is_ok());

        assert_eq!(held(&sim), [("Flux Gizmo".to_owned(), 4)]);
        assert_eq!(listed(&sim), [("Quill Sprocket".to_owned(), 1)]);
        assert_eq!(sim.quick_loot().unwrap().selected, 0);
        assert_ne!(revision(&sim), before);
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Added {
                form_key: GIZMO.to_owned(),
                count: 4
            }]
        );
    }

    #[test]
    fn taking_the_last_stack_leaves_an_empty_list_that_refuses_the_next_take() {
        let mut sim = world_looking_into_bin();
        sim.take_selected(BIN_REF).unwrap();
        sim.take_selected(BIN_REF).unwrap();
        sim.drain_inventory_events();

        assert_eq!(listed(&sim), []);
        assert_eq!(
            sim.take_selected(BIN_REF),
            Err(QuickLootTakeError::Empty(BIN_REF.to_owned()))
        );

        assert_eq!(
            held(&sim),
            [
                ("Flux Gizmo".to_owned(), 4),
                ("Quill Sprocket".to_owned(), 1)
            ]
        );
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn a_take_for_a_container_no_longer_looked_into_changes_nothing() {
        let mut sim = world_looking_into_bin();
        sim.set_aimed_container(Some(aimed(OTHER_BIN_REF, BIN)));

        assert_eq!(
            sim.take_selected(BIN_REF),
            Err(QuickLootTakeError::NotLookedInto {
                requested: BIN_REF.to_owned(),
                looked_into: Some(OTHER_BIN_REF.to_owned()),
            })
        );
        sim.set_aimed_container(None);
        assert!(matches!(
            sim.take_selected(BIN_REF),
            Err(QuickLootTakeError::NotLookedInto {
                looked_into: None,
                ..
            })
        ));

        assert_eq!(held(&sim), []);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));
        assert_eq!(listed(&sim).len(), 2);
    }

    #[test]
    fn a_stack_the_player_cannot_receive_stays_in_the_container() {
        let mut sim = world_looking_into_bin();
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog::default()),
            MarkerDiscoveryStart::Authored,
        );

        assert!(matches!(
            sim.take_selected(BIN_REF),
            Err(QuickLootTakeError::Take(ContainerTakeError::Grant(
                ItemGrantError::UnknownItem { .. }
            )))
        ));

        assert_eq!(listed(&sim)[0], ("Flux Gizmo".to_owned(), 4));
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn a_take_that_leaves_stacks_behind_asks_the_lid_to_open_every_time() {
        let mut sim = world_with_stocked_bin(&MIXED_STOCK);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        assert_eq!(sim.take_selected(BIN_REF), Ok(LidMotion::Open));
        assert_eq!(sim.take_selected(BIN_REF), Ok(LidMotion::Open));
    }

    #[test]
    fn the_take_that_empties_the_container_tells_the_lid_so() {
        let mut sim = world_looking_into_bin();

        assert_eq!(sim.take_selected(BIN_REF), Ok(LidMotion::Open));
        assert_eq!(sim.take_selected(BIN_REF), Ok(LidMotion::Emptied));
    }

    #[test]
    fn a_take_that_fails_asks_nothing_of_the_lid() {
        let mut empty = world_looking_into_bin();
        empty.take_selected(BIN_REF).unwrap();
        empty.take_selected(BIN_REF).unwrap();
        let mut elsewhere = world_looking_into_bin();
        elsewhere.set_aimed_container(Some(aimed(OTHER_BIN_REF, BIN)));
        let mut ungrantable = world_looking_into_bin();
        ungrantable.set_pipboy_catalog(
            Arc::new(PipBoyCatalog::default()),
            MarkerDiscoveryStart::Authored,
        );

        assert!(matches!(
            empty.take_selected(BIN_REF),
            Err(QuickLootTakeError::Empty(_))
        ));
        assert!(matches!(
            elsewhere.take_selected(BIN_REF),
            Err(QuickLootTakeError::NotLookedInto { .. })
        ));
        assert!(matches!(
            ungrantable.take_selected(BIN_REF),
            Err(QuickLootTakeError::Take(_))
        ));
    }

    #[test]
    fn the_selection_moves_down_and_up_and_stops_at_both_ends() {
        let mut sim = world_looking_into_bin();
        let selected = |sim: &SimWorld| sim.quick_loot().unwrap().selected;

        assert!(sim.move_quick_loot_selection(1));
        assert_eq!(selected(&sim), 1);
        let at_bottom = revision(&sim);
        assert!(!sim.move_quick_loot_selection(1), "no wrap to the top");
        assert_eq!(selected(&sim), 1);
        assert_eq!(revision(&sim), at_bottom, "no move, no new revision");

        assert!(sim.move_quick_loot_selection(-5));
        assert_eq!(selected(&sim), 0);
        assert!(!sim.move_quick_loot_selection(-1), "no wrap to the bottom");
        assert_eq!(selected(&sim), 0);
    }

    #[test]
    fn a_take_after_moving_takes_the_newly_selected_stack() {
        let mut sim = world_looking_into_bin();
        sim.move_quick_loot_selection(1);

        sim.take_selected(BIN_REF).unwrap();

        assert_eq!(held(&sim), [("Quill Sprocket".to_owned(), 1)]);
        assert_eq!(listed(&sim), [("Flux Gizmo".to_owned(), 4)]);
        assert_eq!(sim.quick_loot().unwrap().selected, 0);
    }

    #[test]
    fn nothing_moves_without_a_list_or_in_an_empty_one() {
        let mut sim = world_with_bin();
        assert!(!sim.move_quick_loot_selection(1));

        let mut emptied = world_looking_into_bin();
        emptied.take_selected(BIN_REF).unwrap();
        emptied.take_selected(BIN_REF).unwrap();
        assert!(!emptied.move_quick_loot_selection(1));
        assert!(!emptied.move_quick_loot_selection(-1));
    }

    #[test]
    fn what_was_taken_stays_taken_when_the_player_looks_back() {
        let mut sim = world_looking_into_bin();
        sim.take_selected(BIN_REF).unwrap();

        sim.set_aimed_container(None);
        sim.set_aimed_container(Some(aimed(BIN_REF, BIN)));

        assert_eq!(listed(&sim), [("Quill Sprocket".to_owned(), 1)]);
    }
}
