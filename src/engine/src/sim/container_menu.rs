//! The container transfer screen (`ContainerMenu` in its loot mode) as the sim keeps it: the placed
//! container it shows, which of its two panes has the focus, the selected stack of each pane, and
//! the moves of a whole stack between the player and the container. The screen opens on the
//! container the quick-loot list looks into; rendering draws from [`ContainerMenuSnapshot`].
//!
//! Gap until the quantity menu (the next package): a transfer always moves the whole stack.

use super::containers::{ContainerStoreError, ContainerTakeError};
use super::inventory::{InventoryItem, ItemKind, RemoveError};
use super::menu::Menu;
use super::{InventoryEvent, SimWorld};

/// Whether the world stands still behind the transfer screen. Assumption, unmeasured, pending
/// vanilla capture: it does, as behind the Pip-Boy.
pub const PAUSES_WORLD: bool = true;

/// Whether a key stays with the player instead of going into a container. Assumption, unmeasured,
/// pending vanilla capture: the screen refuses to store a key as the Pip-Boy refuses to drop one,
/// with the game setting `sCantPlaceItemInContainer` as its notice.
pub const KEYS_STAY_WITH_THE_PLAYER: bool = true;

/// The game setting whose text tells the player a stack cannot be stored.
pub const CANT_STORE_SETTING: &str = "sCantPlaceItemInContainer";

/// One of the screen's two lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Player,
    Container,
}

impl Pane {
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Pane::Player => Pane::Container,
            Pane::Container => Pane::Player,
        }
    }

    fn index(self) -> usize {
        match self {
            Pane::Player => 0,
            Pane::Container => 1,
        }
    }
}

/// The pane the screen focuses first: the container's, as the movie's constructor switches to
/// the container list.
const FIRST_FOCUS: Pane = Pane::Container;

/// The focus after the panes' contents changed, given how many stacks each pane lists (indexed
/// by [`Pane::index`]). Assumption, unmeasured, pending vanilla capture: the direct reading of
/// the movie's `ValidateListHighlight`, which moves the focus off a list that shows nothing onto
/// the other one when that one shows stacks.
fn settled_focus(focus: Pane, lens: [usize; 2]) -> Pane {
    if lens[focus.index()] == 0 && lens[focus.other().index()] > 0 {
        focus.other()
    } else {
        focus
    }
}

/// The open screen.
#[derive(Debug)]
pub(super) struct ContainerMenuSession {
    ref_key: String,
    /// The record's name; empty when the record has none.
    name: String,
    open_sound: Option<String>,
    close_sound: Option<String>,
    focus: Pane,
    /// The selected row of each pane, by [`Pane::index`]; a row of the pane while it lists any.
    selected: [usize; 2],
}

/// What the screen shows, borrowed from the sim.
#[derive(Clone, Copy, Debug)]
pub struct ContainerMenuSnapshot<'a> {
    pub name: &'a str,
    /// The sound descriptors of the container's record for opening and closing.
    pub open_sound: Option<&'a str>,
    pub close_sound: Option<&'a str>,
    pub focus: Pane,
    /// The player's stacks in inventory order. Bottle caps are no stack and not listed.
    pub player: &'a [InventoryItem],
    /// The container's stacks in store order.
    pub container: &'a [InventoryItem],
    selected: [usize; 2],
    pub caps: u32,
    pub carried_weight: f32,
    pub carry_capacity: f32,
}

impl ContainerMenuSnapshot<'_> {
    pub fn stacks(&self, pane: Pane) -> &[InventoryItem] {
        match pane {
            Pane::Player => self.player,
            Pane::Container => self.container,
        }
    }

    /// The selected row of `pane`; meaningful only while the pane lists stacks.
    pub fn selected(&self, pane: Pane) -> usize {
        self.selected[pane.index()]
    }
}

#[cfg(test)]
impl<'a> ContainerMenuSnapshot<'a> {
    /// A screen on `name` with the first row of each pane selected, for drawing tests.
    pub fn fixture(
        name: &'a str,
        focus: Pane,
        player: &'a [InventoryItem],
        container: &'a [InventoryItem],
    ) -> Self {
        Self {
            name,
            open_sound: None,
            close_sound: None,
            focus,
            player,
            container,
            selected: [0, 0],
            caps: 120,
            carried_weight: 37.5,
            carry_capacity: 210.0,
        }
    }
}

/// Which way a transfer moved a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Took,
    Stored,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContainerMenuError {
    #[error("no container is looked into")]
    NothingLookedInto,
    #[error("the {0:?} menu is already open")]
    MenuOpen(Menu),
    #[error("the container screen is not open")]
    NotOpen,
    #[error("the {0:?} pane lists no stack")]
    EmptyPane(Pane),
    #[error("the player's stack has no item record")]
    NoRecord,
    #[error("item {0} has no catalog entry")]
    UnknownItem(String),
    #[error("item {0} is a key and stays with the player")]
    KeyNotStorable(String),
    #[error(transparent)]
    Take(#[from] ContainerTakeError),
    #[error(transparent)]
    Store(#[from] ContainerStoreError),
    #[error(transparent)]
    Remove(#[from] RemoveError),
}

impl SimWorld {
    /// Opens the transfer screen on the container the quick-loot list looks into, its focus on
    /// the container's pane unless that lists nothing and the player's does. Movement stops and a
    /// carried body is let go, as when the Pip-Boy opens.
    pub fn open_container_menu(&mut self) -> Result<(), ContainerMenuError> {
        if let Some(menu) = self.open_menu() {
            return Err(ContainerMenuError::MenuOpen(menu));
        }
        let looked_into = self
            .looked_into()
            .ok_or(ContainerMenuError::NothingLookedInto)?;
        let record = self.containers.record(&looked_into.base);
        let session = ContainerMenuSession {
            ref_key: looked_into.ref_key.clone(),
            name: looked_into.name.clone(),
            open_sound: record.and_then(|record| record.open_sound.clone()),
            close_sound: record.and_then(|record| record.close_sound.clone()),
            focus: FIRST_FOCUS,
            selected: [0, 0],
        };
        let lens = self.pane_lens(&session.ref_key);
        self.container_menu = Some(ContainerMenuSession {
            focus: settled_focus(FIRST_FOCUS, lens),
            ..session
        });
        self.hold_for_open_menu();
        Ok(())
    }

    /// Closes the transfer screen; false when it was not open.
    pub fn close_container_menu(&mut self) -> bool {
        self.container_menu.take().is_some()
    }

    /// The open transfer screen, if any.
    pub fn container_menu(&self) -> Option<ContainerMenuSnapshot<'_>> {
        let session = self.container_menu.as_ref()?;
        let container = self
            .containers
            .filled(&session.ref_key)
            .map_or(&[][..], |contents| contents.items.as_slice());
        let inventory = &self.pipboy.inventory;
        Some(ContainerMenuSnapshot {
            name: &session.name,
            open_sound: session.open_sound.as_deref(),
            close_sound: session.close_sound.as_deref(),
            focus: session.focus,
            player: &inventory.items,
            container,
            selected: session.selected,
            caps: self.pipboy.caps,
            carried_weight: inventory.carried_weight(),
            carry_capacity: self.pipboy.carry_capacity,
        })
    }

    /// The reference key of the container the open screen shows.
    pub fn container_menu_ref(&self) -> Option<&str> {
        self.container_menu
            .as_ref()
            .map(|session| session.ref_key.as_str())
    }

    /// Moves the selection of the focused pane `step` stacks down (negative: up), stopping at its
    /// first and last stack; true when it moved.
    pub fn move_container_menu_selection(&mut self, step: i32) -> bool {
        let Some(session) = self.container_menu.as_ref() else {
            return false;
        };
        let focus = session.focus;
        let Some(last) = self.pane_lens(&session.ref_key)[focus.index()].checked_sub(1) else {
            return false;
        };
        let current = session.selected[focus.index()];
        let target = current.saturating_add_signed(step as isize).min(last);
        self.select_in_pane(focus, target)
    }

    /// Gives the focus to `pane`; refused (false) when it has it already or lists nothing, as the
    /// movie switches only to a list that shows items.
    pub fn switch_container_menu_pane(&mut self, pane: Pane) -> bool {
        let Some(session) = self.container_menu.as_ref() else {
            return false;
        };
        if session.focus == pane || self.pane_lens(&session.ref_key)[pane.index()] == 0 {
            return false;
        }
        if let Some(session) = self.container_menu.as_mut() {
            session.focus = pane;
        }
        true
    }

    /// The pointer rests on `row` of `pane`: that pane takes the focus and selects the row. True
    /// when the selected stack changed; a row the pane does not list changes nothing.
    pub fn point_container_menu_at(&mut self, pane: Pane, row: usize) -> bool {
        let Some(session) = self.container_menu.as_ref() else {
            return false;
        };
        if row >= self.pane_lens(&session.ref_key)[pane.index()] {
            return false;
        }
        let focus_changed = session.focus != pane;
        if let Some(session) = self.container_menu.as_mut() {
            session.focus = pane;
        }
        self.select_in_pane(pane, row) || focus_changed
    }

    /// Moves the selected stack of the focused pane to the other side, whole, with its own data
    /// (see [`Inventory::add_moved`]): a stored stack leaves the player as a dropped one does,
    /// unequipped and without its favourite slot, and a key stays with the player
    /// ([`KEYS_STAY_WITH_THE_PLAYER`]). The selection stays on its row, or the last one when the
    /// bottom stack went, and the focus moves off a pane left empty. On `Err` nothing changed.
    pub fn transfer_container_menu_selection(&mut self) -> Result<Transfer, ContainerMenuError> {
        let session = self
            .container_menu
            .as_ref()
            .ok_or(ContainerMenuError::NotOpen)?;
        let (ref_key, focus) = (session.ref_key.clone(), session.focus);
        let selected = session.selected[focus.index()];
        let transfer = match focus {
            Pane::Container => {
                let (item, count) = self
                    .containers
                    .filled(&ref_key)
                    .and_then(|contents| contents.items.get(selected))
                    .map(|stack| (stack.id, stack.count))
                    .ok_or(ContainerMenuError::EmptyPane(focus))?;
                self.take_stack(&ref_key, item, count)?;
                Transfer::Took
            }
            Pane::Player => {
                self.store_stack(&ref_key, selected)?;
                Transfer::Stored
            }
        };
        self.settle_container_menu();
        Ok(transfer)
    }

    /// Moves the player's stack on `row` into the container `ref_key`, with its event. The units
    /// leave the inventory as a drop takes them, so an emptied stack takes its equipped state and
    /// favourite slot along.
    fn store_stack(&mut self, ref_key: &str, row: usize) -> Result<(), ContainerMenuError> {
        let stack = self
            .pipboy
            .inventory
            .items
            .get(row)
            .ok_or(ContainerMenuError::EmptyPane(Pane::Player))?;
        let (item, count) = (stack.id, stack.count);
        let form_key = stack.form_key.clone().ok_or(ContainerMenuError::NoRecord)?;
        let kind = self
            .pipboy
            .catalog
            .item(&form_key)
            .ok_or_else(|| ContainerMenuError::UnknownItem(form_key.clone()))?
            .kind;
        if KEYS_STAY_WITH_THE_PLAYER && kind == ItemKind::Key {
            return Err(ContainerMenuError::KeyNotStorable(form_key));
        }
        let contents = self.containers.with_units(ref_key, stack, count)?;
        self.pipboy.inventory.remove_units(item, count)?;
        self.containers.commit(ref_key, contents);
        self.inventory_events
            .push(InventoryEvent::Stored { form_key, count });
        self.container_contents_changed(ref_key);
        Ok(())
    }

    /// Keeps each pane's selection on one of its rows and the focus off an empty pane.
    fn settle_container_menu(&mut self) {
        let Some(ref_key) = self.container_menu_ref().map(str::to_owned) else {
            return;
        };
        let lens = self.pane_lens(&ref_key);
        if let Some(session) = self.container_menu.as_mut() {
            for (selected, len) in session.selected.iter_mut().zip(lens) {
                *selected = (*selected).min(len.saturating_sub(1));
            }
            session.focus = settled_focus(session.focus, lens);
        }
    }

    fn select_in_pane(&mut self, pane: Pane, row: usize) -> bool {
        let Some(session) = self.container_menu.as_mut() else {
            return false;
        };
        let selected = &mut session.selected[pane.index()];
        let moved = *selected != row;
        *selected = row;
        moved
    }

    /// How many stacks each pane lists, by [`Pane::index`].
    fn pane_lens(&self, ref_key: &str) -> [usize; 2] {
        let container = self
            .containers
            .filled(ref_key)
            .map_or(0, |contents| contents.items.len());
        [self.pipboy.inventory.items.len(), container]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::containers::{
        ContainerCatalog, ContainerDefinition, ContainerEntry, ContainerStore,
    };
    use crate::sim::inventory::{FavouriteSlot, ItemDetails};
    use crate::sim::pipboy::PipBoyCatalog;
    use crate::sim::pipboy::test_support::definition;
    use crate::sim::quick_loot::AimedContainer;
    use crate::sim::test_world::world_with;

    const BIN: &str = "0C2001:Test.esm";
    const BIN_REF: &str = "0C2F01:Test.esm";
    const GIZMO: &str = "0AC001:Test.esm";
    const SPROCKET: &str = "0AC002:Test.esm";
    const COIL: &str = "0AC003:Test.esm";
    const UNKNOWN: &str = "0AC0FF:Test.esm";
    const BIN_OPENS: &str = "0AD001:Test.esm";

    fn entry(item: &str, count: u32) -> ContainerEntry {
        ContainerEntry {
            item: item.to_owned(),
            count,
        }
    }

    /// A world looking into a test bin that holds `entries`; the player holds 3 coils.
    fn world_looking_into(entries: Vec<ContainerEntry>) -> SimWorld {
        let mut sim = world_with(&[]);
        sim.set_pipboy_catalog(Arc::new(PipBoyCatalog {
            items: vec![
                definition(GIZMO, "Flux Gizmo"),
                definition(SPROCKET, "Quill Sprocket"),
                definition(COIL, "Zeta Coil"),
            ],
            ..PipBoyCatalog::default()
        }));
        sim.install_containers(ContainerStore::new(
            Arc::new(ContainerCatalog::new([ContainerDefinition {
                form_key: BIN.to_owned(),
                editor_id: None,
                name: Some("Test Bin".to_owned()),
                entries,
                open_sound: Some(BIN_OPENS.to_owned()),
                close_sound: None,
                take_all_sound: None,
            }])),
            Arc::default(),
            1,
        ));
        sim.restore_units(COIL, 3).unwrap();
        sim.set_aimed_container(Some(AimedContainer {
            ref_key: BIN_REF.to_owned(),
            base: BIN.to_owned(),
        }));
        sim
    }

    fn open_on(entries: Vec<ContainerEntry>) -> SimWorld {
        let mut sim = world_looking_into(entries);
        sim.open_container_menu().unwrap();
        sim
    }

    fn open_on_bin() -> SimWorld {
        open_on(vec![entry(GIZMO, 4), entry(SPROCKET, 1)])
    }

    fn names(sim: &SimWorld, pane: Pane) -> Vec<(String, u32)> {
        sim.container_menu()
            .unwrap()
            .stacks(pane)
            .iter()
            .map(|stack| (stack.name.clone(), stack.count))
            .collect()
    }

    fn stack(name: &str, count: u32) -> (String, u32) {
        (name.to_owned(), count)
    }

    fn focus(sim: &SimWorld) -> Pane {
        sim.container_menu().unwrap().focus
    }

    fn selected(sim: &SimWorld, pane: Pane) -> usize {
        sim.container_menu().unwrap().selected(pane)
    }

    #[test]
    fn opening_shows_both_sides_with_the_container_focused_and_is_the_open_menu() {
        let sim = open_on_bin();

        let menu = sim.container_menu().unwrap();
        assert_eq!(menu.name, "Test Bin");
        assert_eq!((menu.open_sound, menu.close_sound), (Some(BIN_OPENS), None));
        assert_eq!(menu.focus, Pane::Container);
        assert_eq!(sim.open_menu(), Some(Menu::Container));
        assert_eq!(
            names(&sim, Pane::Container),
            [stack("Flux Gizmo", 4), stack("Quill Sprocket", 1)]
        );
        assert_eq!(names(&sim, Pane::Player), [stack("Zeta Coil", 3)]);
        assert_eq!(menu.carried_weight, 6.0);
    }

    #[test]
    fn opening_needs_a_container_looked_into_and_no_other_menu() {
        let mut sim = world_looking_into(vec![entry(GIZMO, 1)]);
        sim.set_aimed_container(None);
        assert_eq!(
            sim.open_container_menu(),
            Err(ContainerMenuError::NothingLookedInto)
        );

        let mut sim = open_on_bin();
        assert_eq!(
            sim.open_container_menu(),
            Err(ContainerMenuError::MenuOpen(Menu::Container))
        );
    }

    #[test]
    fn the_pipboy_does_not_open_over_the_container_screen() {
        let mut sim = open_on_bin();

        sim.apply(crate::sim::SimCommand::PipBoy(
            crate::sim::pipboy::PipBoyAction::Open,
        ));

        assert_eq!(sim.open_menu(), Some(Menu::Container));
    }

    #[test]
    fn the_world_time_behind_the_screen_follows_whether_it_pauses() {
        let mut sim = open_on_bin();
        let expected = if PAUSES_WORLD { 0.0 } else { 0.5 };
        assert_eq!(sim.world_dt(0.5), expected);

        sim.close_container_menu();
        assert_eq!(sim.world_dt(0.5), 0.5);
    }

    #[test]
    fn closing_ends_the_screen_once() {
        let mut sim = open_on_bin();

        assert!(sim.close_container_menu());
        assert!(!sim.close_container_menu());
        assert_eq!(sim.open_menu(), None);
        assert!(sim.container_menu().is_none());
    }

    #[test]
    fn an_empty_container_opens_with_the_player_focused() {
        let sim = open_on(vec![]);

        assert_eq!(focus(&sim), Pane::Player);
        assert_eq!(names(&sim, Pane::Container), []);
    }

    #[test]
    fn taking_moves_the_whole_selected_stack_to_the_player_with_an_added_event() {
        let mut sim = open_on_bin();
        sim.drain_inventory_events();

        assert_eq!(sim.transfer_container_menu_selection(), Ok(Transfer::Took));

        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Zeta Coil", 3), stack("Flux Gizmo", 4)]
        );
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Added {
                form_key: GIZMO.to_owned(),
                count: 4
            }]
        );
    }

    #[test]
    fn storing_moves_the_whole_selected_stack_into_the_container_with_a_stored_event() {
        let mut sim = open_on_bin();
        assert!(sim.switch_container_menu_pane(Pane::Player));
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            Ok(Transfer::Stored)
        );

        assert_eq!(
            names(&sim, Pane::Container),
            [
                stack("Flux Gizmo", 4),
                stack("Quill Sprocket", 1),
                stack("Zeta Coil", 3)
            ]
        );
        assert_eq!(names(&sim, Pane::Player), []);
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Stored {
                form_key: COIL.to_owned(),
                count: 3
            }]
        );
    }

    #[test]
    fn a_stored_stack_keeps_its_own_data_but_arrives_unequipped_without_a_favourite_slot() {
        let mut sim = open_on_bin();
        let coil = &mut sim.pipboy.inventory.items[0];
        coil.equipped = true;
        coil.favourite = Some(FavouriteSlot(4));
        coil.legendary = true;
        coil.details = ItemDetails::Junk(vec![]);
        sim.switch_container_menu_pane(Pane::Player);

        sim.transfer_container_menu_selection().unwrap();

        let menu = sim.container_menu().unwrap();
        let stored = &menu.container[2];
        assert_eq!((stored.name.as_str(), stored.count), ("Zeta Coil", 3));
        assert!(stored.legendary);
        assert_eq!(stored.details, ItemDetails::Junk(vec![]));
        assert!(!stored.equipped);
        assert_eq!(stored.favourite, None);
        assert!(menu.player.is_empty(), "the slot left with the stack");
    }

    #[test]
    fn a_legendary_stack_taken_back_stays_its_own_legendary_stack() {
        let mut sim = open_on(vec![entry(COIL, 2)]);
        sim.containers.inventories_mut(BIN_REF).items[0].legendary = true;

        sim.transfer_container_menu_selection().unwrap();

        let coils: Vec<(u32, bool)> = sim
            .pipboy
            .inventory
            .items
            .iter()
            .map(|stack| (stack.count, stack.legendary))
            .collect();
        assert_eq!(coils, [(3, false), (2, true)]);
    }

    #[test]
    fn a_key_is_refused_and_stays_with_the_player() {
        let mut sim = open_on_bin();
        Arc::make_mut(&mut sim.pipboy.catalog)
            .items
            .iter_mut()
            .find(|item| item.form_key == COIL)
            .unwrap()
            .kind = ItemKind::Key;
        sim.switch_container_menu_pane(Pane::Player);
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::KeyNotStorable(COIL.to_owned()))
        );
        assert_eq!(names(&sim, Pane::Player), [stack("Zeta Coil", 3)]);
        assert_eq!(names(&sim, Pane::Container).len(), 2);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn what_moved_shows_in_the_quick_loot_list_of_the_same_container() {
        let mut sim = open_on_bin();
        let revision = sim.quick_loot().unwrap().revision;

        sim.transfer_container_menu_selection().unwrap();

        let list = sim.quick_loot().unwrap();
        assert_ne!(list.revision, revision);
        assert_eq!(list.stacks.len(), 1);
    }

    #[test]
    fn the_selection_clamps_to_the_new_last_row_when_the_bottom_stack_leaves() {
        let mut sim = open_on_bin();
        assert!(sim.move_container_menu_selection(1));

        sim.transfer_container_menu_selection().unwrap();

        assert_eq!(selected(&sim, Pane::Container), 0);
        assert_eq!(names(&sim, Pane::Container), [stack("Flux Gizmo", 4)]);
    }

    #[test]
    fn emptying_the_focused_pane_moves_the_focus_to_the_other() {
        let mut sim = open_on(vec![entry(GIZMO, 2)]);

        sim.transfer_container_menu_selection().unwrap();

        assert_eq!(names(&sim, Pane::Container), []);
        assert_eq!(focus(&sim), Pane::Player);
    }

    #[test]
    fn with_both_panes_empty_a_transfer_is_refused_and_changes_nothing() {
        let mut sim = world_looking_into(vec![]);
        sim.pipboy.inventory.items.clear();
        sim.open_container_menu().unwrap();
        sim.drain_inventory_events();
        assert_eq!(focus(&sim), Pane::Container);

        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::EmptyPane(Pane::Container))
        );
        assert_eq!(sim.drain_inventory_events(), []);
        assert!(!sim.move_container_menu_selection(1));
    }

    #[test]
    fn switching_panes_needs_a_pane_with_stacks_that_is_not_focused_already() {
        let mut sim = open_on(vec![entry(GIZMO, 1)]);
        assert!(!sim.switch_container_menu_pane(Pane::Container));
        assert!(sim.switch_container_menu_pane(Pane::Player));
        assert_eq!(focus(&sim), Pane::Player);

        sim.transfer_container_menu_selection().unwrap();
        assert_eq!(names(&sim, Pane::Player), []);
        assert_eq!(focus(&sim), Pane::Container);
        assert!(!sim.switch_container_menu_pane(Pane::Player));
    }

    #[test]
    fn each_pane_keeps_its_own_selection_and_moves_stop_at_both_ends() {
        let mut sim = open_on_bin();

        assert!(sim.move_container_menu_selection(5));
        assert_eq!(selected(&sim, Pane::Container), 1);
        assert!(!sim.move_container_menu_selection(1), "no wrap");
        sim.switch_container_menu_pane(Pane::Player);
        assert_eq!(selected(&sim, Pane::Player), 0);
        assert!(!sim.move_container_menu_selection(-1), "no wrap");
        sim.switch_container_menu_pane(Pane::Container);
        assert_eq!(selected(&sim, Pane::Container), 1);
    }

    #[test]
    fn pointing_at_a_row_focuses_its_pane_and_selects_it() {
        let mut sim = open_on_bin();

        assert!(sim.point_container_menu_at(Pane::Player, 0));
        assert_eq!(focus(&sim), Pane::Player);
        assert!(!sim.point_container_menu_at(Pane::Player, 0));
        assert!(
            !sim.point_container_menu_at(Pane::Container, 7),
            "no such row"
        );
        assert_eq!(focus(&sim), Pane::Player);
        assert!(sim.point_container_menu_at(Pane::Container, 1));
        assert_eq!(selected(&sim, Pane::Container), 1);
    }

    #[test]
    fn a_stack_the_container_cannot_take_stays_with_the_player() {
        let mut sim = open_on_bin();
        sim.switch_container_menu_pane(Pane::Player);
        sim.pipboy.inventory.items[0].form_key = Some(UNKNOWN.to_owned());
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::UnknownItem(UNKNOWN.to_owned()))
        );
        assert_eq!(names(&sim, Pane::Player), [stack("Zeta Coil", 3)]);
        assert_eq!(names(&sim, Pane::Container).len(), 2);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn nothing_moves_while_the_screen_is_closed() {
        let mut sim = world_looking_into(vec![entry(GIZMO, 1)]);

        assert!(!sim.move_container_menu_selection(1));
        assert!(!sim.switch_container_menu_pane(Pane::Player));
        assert!(!sim.point_container_menu_at(Pane::Player, 0));
        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::NotOpen)
        );
    }

    #[test]
    fn the_focus_settles_on_a_pane_with_stacks_when_its_own_is_empty() {
        assert_eq!(settled_focus(Pane::Container, [2, 0]), Pane::Player);
        assert_eq!(settled_focus(Pane::Player, [0, 1]), Pane::Container);
        assert_eq!(settled_focus(Pane::Container, [0, 0]), Pane::Container);
        assert_eq!(settled_focus(Pane::Player, [1, 1]), Pane::Player);
    }
}
