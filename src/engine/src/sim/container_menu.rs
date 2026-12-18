//! The container transfer screen (`ContainerMenu` in its loot mode) as the sim keeps it: the placed
//! container it shows, which of its two panes has the focus, each pane's filter, sort mode and
//! selected stack, the quantity menu while it is open, and the moves of stacks between the player
//! and the container. The screen opens on the container the quick-loot list looks into;
//! rendering draws from [`ContainerMenuSnapshot`]. What the movie decides about the lists (its
//! filters, the quantity menu's threshold) is installed once as [`ContainerMenuRules`].

use super::containers::{ContainerStoreError, ContainerTakeError};
use super::inventory::{
    Inventory, InventoryCategory, InventoryItem, ItemId, ItemKind, RemoveError, SortMode,
};
use super::menu::Menu;
use super::quantity::Quantity;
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

/// The smallest count the quantity menu offers: the movie's `modifyQuantity` keeps the count at
/// `Math.max(1, ..)`.
const SMALLEST_QUANTITY: u32 = 1;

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

    pub fn index(self) -> usize {
        match self {
            Pane::Player => 0,
            Pane::Container => 1,
        }
    }
}

/// The pane the screen focuses first: the container's, as the movie's constructor switches to
/// the container list.
const FIRST_FOCUS: Pane = Pane::Container;

/// The pane whose rows never ask how many: a press moves the whole stack. The movie's item press
/// skips the quantity menu for an entry flagged so
/// (`ContainerMenu.onItemPress#($1.target as ItemList).selectedEntry.suppressQuantityMenu==`), a
/// flag the game's code sets. Which list's entries carry it is measured in the original, job
/// 20261214-1809-cl_xfer_click: Enter on the container's aid stack of 5 (part `cl_xfer_take5`,
/// frames `q_a`, `q_b`) and on its ammunition stack of 40 (part `cl_xfer_qty40`, frame
/// `qs_panel`) moved the whole stack with no quantity menu, while the player's stacks of 6 and 67
/// opened it (parts `cl_xfer_store6`, frames `q_a`, `q_b`, and `cl_xfer_qty40`, frames
/// `qs_accept_a`, `qs_accept_b`).
const WHOLE_STACK_PANE: Pane = Pane::Container;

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

/// The filter a pane steps to from `filter`, `step` filters on at a time (negative: back), wrapping
/// past either end: the first whose count in `lens` (by filter) is above zero, `filter` itself
/// last; `None` when no filter lists a stack.
fn next_listing_filter(filter: usize, step: i32, lens: &[usize]) -> Option<usize> {
    let count = lens.len() as i64;
    (1..=count)
        .map(|times| (filter as i64 + i64::from(step) * times).rem_euclid(count) as usize)
        .find(|candidate| lens[*candidate] > 0)
}

/// A set of inventory categories: what one filter shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CategorySet(u8);

impl CategorySet {
    pub const ALL: Self = Self((1 << InventoryCategory::ALL.len()) - 1);

    pub fn of(categories: impl IntoIterator<Item = InventoryCategory>) -> Self {
        Self(
            categories
                .into_iter()
                .fold(0, |bits, category| bits | Self::bit(category)),
        )
    }

    fn bit(category: InventoryCategory) -> u8 {
        1 << category as u8
    }

    pub fn contains(self, category: InventoryCategory) -> bool {
        self.0 & Self::bit(category) != 0
    }

    /// The sort modes a list of these categories cycles through, in the Pip-Boy's order
    /// ([`SortMode::ALL`]): every mode one of its categories offers in its Pip-Boy list, and the
    /// name order always. Measured in the original, job 20261214-1809-cl_xfer_click: the mixed
    /// list of every category went from the name order to damage, then to rate of fire, on both
    /// panes (part `cl_xfer_nav`, frames `nav_z_cab_1`, `nav_z_cab_2`; part
    /// `cl_xfer_player_keys`, frames `pk_z_1`, `pk_z_2`). Assumption, unmeasured: the modes
    /// after those, and a list of one category offering that category's modes.
    pub fn sort_modes(self) -> Vec<SortMode> {
        SortMode::ALL
            .into_iter()
            .filter(|mode| {
                *mode == SortMode::Alphabetical
                    || InventoryCategory::ALL
                        .into_iter()
                        .any(|category| self.contains(category) && mode.is_valid_for(category))
            })
            .collect()
    }
}

/// What the movie decides about the screen's lists, read from its layout document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerMenuRules {
    /// What each filter shows, in the order the filter keys cycle through them.
    pub filters: Vec<CategorySet>,
    /// The filter each pane starts on, by [`Pane::index`].
    pub start_filters: [usize; 2],
    /// On a pane that asks how many, a stack of more units than this opens the quantity menu.
    pub quantity_threshold: u32,
    /// The units a press moves of a stack the quantity menu is not opened for, on a pane that
    /// asks how many; at most the stack.
    pub small_stack_units: u32,
}

impl Default for ContainerMenuRules {
    /// One filter that shows everything, no quantity menu and whole stacks moved: what the screen
    /// does before the movie's rules are installed.
    fn default() -> Self {
        Self {
            filters: vec![CategorySet::ALL],
            start_filters: [0, 0],
            quantity_threshold: u32::MAX,
            small_stack_units: u32::MAX,
        }
    }
}

/// What a pane shows of its state: its selected row, its filter and that filter's sort mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShownPane {
    /// The selected row, a row of the pane while it lists any; `None` while it selects none, the
    /// movie's `selectedIndex` of -1.
    selected: Option<usize>,
    filter: usize,
    sort: SortMode,
}

/// One pane's own state.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PaneState {
    /// See [`ShownPane::selected`].
    selected: Option<usize>,
    filter: usize,
    /// The sort mode of each filter, by filter: a filter keeps its own. Measured in the original,
    /// job 20261214-1809-cl_xfer_click, part `cl_xfer_nav`: after two sorts on the first filter,
    /// every other filter listed in the name order with the plain sort label (frames `nav_c_f01`
    /// to `nav_c_f07`), and the first showed its rate of fire order again when the cycle came
    /// back to it (frames `nav_c_f08`, `nav_c_b01`).
    sorts: Vec<SortMode>,
}

impl PaneState {
    /// A pane on `filter`, its first row selected and every filter on its first sort mode.
    fn new(filter: usize, filters: &[CategorySet]) -> Self {
        Self {
            selected: Some(0),
            filter,
            sorts: filters.iter().map(|shows| shows.sort_modes()[0]).collect(),
        }
    }

    fn sort(&self) -> SortMode {
        self.sorts[self.filter]
    }

    fn shown(&self) -> ShownPane {
        ShownPane {
            selected: self.selected,
            filter: self.filter,
            sort: self.sort(),
        }
    }
}

/// The quantity menu: how many units of which pane's stack a transfer moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuantityPrompt {
    pub pane: Pane,
    pub quantity: Quantity,
}

/// The open screen.
#[derive(Debug)]
pub(super) struct ContainerMenuSession {
    ref_key: String,
    /// The record's name; empty when the record has none.
    name: String,
    stealing: bool,
    open_sound: Option<String>,
    close_sound: Option<String>,
    take_all_sound: Option<String>,
    focus: Pane,
    /// By [`Pane::index`].
    panes: [PaneState; 2],
    quantity: Option<QuantityPrompt>,
}

/// What the screen shows, borrowed from the sim.
#[derive(Clone, Debug)]
pub struct ContainerMenuSnapshot<'a> {
    pub name: &'a str,
    /// Taking from the container is stealing: its pane shows in the warning tone.
    pub stealing: bool,
    /// The sound descriptors of the container's record for opening, closing and taking all.
    pub open_sound: Option<&'a str>,
    pub close_sound: Option<&'a str>,
    pub take_all_sound: Option<&'a str>,
    pub focus: Pane,
    /// The stacks each pane lists, by [`Pane::index`]: those of its filter, in its sort order.
    /// Bottle caps are no stack and not listed.
    listed: [Vec<&'a InventoryItem>; 2],
    panes: [ShownPane; 2],
    pub quantity: Option<QuantityPrompt>,
    /// What the player carries, which the item card compares and counts against.
    pub player_inventory: &'a Inventory,
    /// The components the player tagged for search.
    pub tagged_components: &'a [String],
    pub caps: u32,
    pub carried_weight: f32,
    pub carry_capacity: f32,
}

impl<'a> ContainerMenuSnapshot<'a> {
    pub fn stacks(&self, pane: Pane) -> &[&'a InventoryItem] {
        &self.listed[pane.index()]
    }

    /// The selected row of `pane`: only the focused pane has one, while it lists stacks, as the
    /// movie's `SwitchLists` sets the `selectedIndex` of the list losing the focus to -1, and while
    /// it selects one.
    pub fn selected(&self, pane: Pane) -> Option<usize> {
        if pane != self.focus || self.stacks(pane).is_empty() {
            return None;
        }
        self.panes[pane.index()].selected
    }

    /// The stack selected in `pane`, if it has a selection.
    pub fn selected_stack(&self, pane: Pane) -> Option<&'a InventoryItem> {
        self.stacks(pane).get(self.selected(pane)?).copied()
    }

    /// The index of `pane`'s filter in the movie's filter table.
    pub fn filter(&self, pane: Pane) -> usize {
        self.panes[pane.index()].filter
    }

    pub fn sort(&self, pane: Pane) -> SortMode {
        self.panes[pane.index()].sort
    }
}

#[cfg(test)]
impl<'a> ContainerMenuSnapshot<'a> {
    /// A screen on `name` with every pane on its first filter and first row, for drawing tests.
    pub fn fixture(
        name: &'a str,
        focus: Pane,
        player: &'a Inventory,
        container: &'a [InventoryItem],
    ) -> Self {
        let pane = ShownPane {
            selected: Some(0),
            filter: 0,
            sort: SortMode::default(),
        };
        Self {
            name,
            stealing: false,
            open_sound: None,
            close_sound: None,
            take_all_sound: None,
            focus,
            listed: [player.items.iter().collect(), container.iter().collect()],
            panes: [pane; 2],
            quantity: None,
            player_inventory: player,
            tagged_components: &[],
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

/// What asking for a transfer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferOutcome {
    Moved(Transfer),
    /// The stack is larger than the movie moves at once: the quantity menu opened.
    AskedQuantity,
}

/// What a take all moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeAll {
    /// How many stacks moved; a stack that could not move stays, and is logged.
    pub moved: usize,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ContainerMenuError {
    #[error("no container is looked into")]
    NothingLookedInto,
    #[error("the {0:?} menu is already open")]
    MenuOpen(Menu),
    #[error("the container screen is not open")]
    NotOpen,
    #[error("the {0:?} pane lists no stack")]
    EmptyPane(Pane),
    #[error("the {0:?} pane selects no stack")]
    NoSelection(Pane),
    #[error("the quantity menu is open")]
    QuantityOpen,
    #[error("the quantity menu is not open")]
    NoQuantity,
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

/// The stacks of `inventory` a pane in `state` lists.
fn listed<'a>(
    inventory: &'a Inventory,
    rules: &ContainerMenuRules,
    state: ShownPane,
) -> Vec<&'a InventoryItem> {
    let shows = rules.filters[state.filter];
    inventory.listed_where(|category| shows.contains(category), state.sort)
}

impl SimWorld {
    /// Installs what the movie decides about the screen's lists; the next screen follows them.
    pub fn install_container_menu_rules(&mut self, rules: ContainerMenuRules) {
        self.container_menu_rules = rules;
    }

    /// Opens the transfer screen on the container the quick-loot list looks into, each pane on
    /// its first filter and row, sorted by the first sort mode of its filter, and its focus on
    /// the container's pane unless that lists nothing and the player's does. Movement stops and a
    /// carried body is let go, as when the Pip-Boy opens. Assumption, unmeasured, pending vanilla
    /// capture: every opening starts afresh, nothing of an earlier screen is kept.
    pub fn open_container_menu(&mut self) -> Result<(), ContainerMenuError> {
        if let Some(menu) = self.open_menu() {
            return Err(ContainerMenuError::MenuOpen(menu));
        }
        let looked_into = self
            .looked_into()
            .ok_or(ContainerMenuError::NothingLookedInto)?;
        let record = self.containers.record(&looked_into.base);
        let rules = &self.container_menu_rules;
        let pane = |pane: Pane| PaneState::new(rules.start_filters[pane.index()], &rules.filters);
        self.container_menu = Some(ContainerMenuSession {
            ref_key: looked_into.ref_key.clone(),
            name: looked_into.name.clone(),
            stealing: looked_into.stealing,
            open_sound: record.and_then(|record| record.open_sound.clone()),
            close_sound: record.and_then(|record| record.close_sound.clone()),
            take_all_sound: record.and_then(|record| record.take_all_sound.clone()),
            focus: FIRST_FOCUS,
            panes: [pane(Pane::Player), pane(Pane::Container)],
            quantity: None,
        });
        self.settle_focus();
        self.hold_for_open_menu();
        Ok(())
    }

    /// Closes the transfer screen, with its quantity menu if open; false when it was not open.
    pub fn close_container_menu(&mut self) -> bool {
        self.container_menu.take().is_some()
    }

    /// The open transfer screen, if any.
    pub fn container_menu(&self) -> Option<ContainerMenuSnapshot<'_>> {
        let session = self.container_menu.as_ref()?;
        let inventory = &self.pipboy.inventory;
        Some(ContainerMenuSnapshot {
            name: &session.name,
            stealing: session.stealing,
            open_sound: session.open_sound.as_deref(),
            close_sound: session.close_sound.as_deref(),
            take_all_sound: session.take_all_sound.as_deref(),
            focus: session.focus,
            listed: self.listed_panes(session),
            panes: session.panes.each_ref().map(PaneState::shown),
            quantity: session.quantity,
            player_inventory: inventory,
            tagged_components: &self.pipboy.tagged_components,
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
    /// first and last stack; true when it moved. Nothing moves while the quantity menu is open.
    /// Assumption, unmeasured: from no selection a step down reaches the first row and a step up
    /// moves nothing, the direct reading of a selected index of -1 under the list's
    /// `moveSelectionUp`, which moves only above row 0
    /// (`Shared.AS3.BSScrollingList.moveSelectionUp#selectedIndex>` 0).
    pub fn move_container_menu_selection(&mut self, step: i32) -> bool {
        let Some(session) = self.list_session() else {
            return false;
        };
        let focus = session.focus;
        let Some(last) = self.pane_lens(session)[focus.index()].checked_sub(1) else {
            return false;
        };
        let target = match session.panes[focus.index()].selected {
            Some(row) => row.saturating_add_signed(step as isize),
            None if step > 0 => step as usize - 1,
            None => return false,
        };
        self.select_in_pane(focus, target.min(last))
    }

    /// The pointer entered `row` of `pane`: that pane takes the focus and selects the row, the
    /// only way the focus moves to a pane of the player's choice, as the engine offers no
    /// gamepad. True when the focused pane or its selected row changed; a row the pane does not
    /// list changes nothing.
    pub fn point_container_menu_at(&mut self, pane: Pane, row: usize) -> bool {
        let Some(session) = self.list_session() else {
            return false;
        };
        if row >= self.pane_lens(session)[pane.index()] {
            return false;
        }
        let focus_changed = session.focus != pane;
        self.session_mut(|session| session.focus = pane);
        self.select_in_pane(pane, row) || focus_changed
    }

    /// Moves the focused pane `step` filters on (negative: back), wrapping past either end and
    /// passing over every filter that lists nothing; the new filter lists in its own sort mode.
    /// The selection keeps its row, or the last row of a shorter list; a pane that selected none
    /// selects its first row, as the movie's `changeItemFilter` sets a selected clip index of -1
    /// to 0 (`ContainerMenu.changeItemFilter#$1.selectedClipIndex==` -1,
    /// `#$1.selectedClipIndex=` 0). True when the filter changed; a pane that lists nothing on any
    /// filter keeps its own. Measured in the original, job 20261214-1809-cl_xfer_click: from a
    /// container holding only junk the next filter was the junk one, the four empty filters
    /// between passed over (part `cl_xfer_filter`, frame `ef_next`), and the selection kept its
    /// row across filter changes, clamped to a shorter list's last (part `cl_xfer_nav`, frames
    /// `nav_c_f01` to `nav_c_f03`; part `cl_xfer_filter`, frame `ef_prev`).
    pub fn cycle_container_menu_filter(&mut self, step: i32) -> bool {
        let Some(session) = self.list_session() else {
            return false;
        };
        let focus = session.focus;
        let lens = self.filter_lens(session, focus);
        let current = session.panes[focus.index()].filter;
        let Some(filter) =
            next_listing_filter(current, step, &lens).filter(|filter| *filter != current)
        else {
            return false;
        };
        self.session_mut(|session| {
            let pane = &mut session.panes[focus.index()];
            pane.filter = filter;
            let last = lens[filter] - 1;
            pane.selected = Some(pane.selected.map_or(0, |row| row.min(last)));
        });
        true
    }

    /// Moves the focused pane's filter on to the next sort mode it offers; the other pane and the
    /// other filters keep theirs. False while the quantity menu is open. Measured in the original,
    /// job 20261214-1809-cl_xfer_click: Z re-ordered the focused container list and left the
    /// player's as it was (part `cl_xfer_nav`, frames `nav_z_cab_1`, `nav_z_cab_2`). Assumption,
    /// unmeasured, pending vanilla capture: the selection keeps its row, whichever stack the new
    /// order puts there.
    pub fn cycle_container_menu_sort(&mut self) -> bool {
        let filters = self.container_menu_rules.filters.clone();
        self.session_mut(|session| {
            if session.quantity.is_some() {
                return false;
            }
            let pane = &mut session.panes[session.focus.index()];
            let filter = pane.filter;
            let next = pane.sort().next_in(&filters[filter].sort_modes());
            let changed = next != pane.sort();
            pane.sorts[filter] = next;
            changed
        })
        .unwrap_or(false)
    }

    /// Asks to move the selected stack of the focused pane to the other side (see
    /// [`Self::move_container_menu_units`]): on [`WHOLE_STACK_PANE`] the whole stack moves; on the
    /// other a stack of more units than the movie's threshold opens the quantity menu, at the whole
    /// stack, and a smaller one moves [`ContainerMenuRules::small_stack_units`] of it. On `Err`
    /// nothing changed. Measured in the original, job 20261214-1809-cl_xfer_click: the player's
    /// ammunition stack of 5 lost one unit to Enter with no quantity menu (part `cl_xfer_store5`,
    /// frames `q_a`, `q_b`), one of 6 opened the menu at 6 (part `cl_xfer_store6`, frames `q_a`,
    /// `q_b`), so the threshold is the last count that does not ask.
    pub fn transfer_container_menu_selection(
        &mut self,
    ) -> Result<TransferOutcome, ContainerMenuError> {
        let (focus, item, count) = self.focused_selection()?;
        let rules = &self.container_menu_rules;
        let units = if focus == WHOLE_STACK_PANE {
            count
        } else if count <= rules.quantity_threshold {
            count.min(rules.small_stack_units)
        } else {
            let quantity = Quantity::new(item, count, SMALLEST_QUANTITY);
            self.session_mut(|session| {
                session.quantity = Some(QuantityPrompt {
                    pane: focus,
                    quantity,
                });
            });
            return Ok(TransferOutcome::AskedQuantity);
        };
        let transfer = self.move_container_menu_units(focus, item, units)?;
        Ok(TransferOutcome::Moved(transfer))
    }

    /// The focused pane, its selected stack and that stack's count, while the lists take input.
    fn focused_selection(&self) -> Result<(Pane, ItemId, u32), ContainerMenuError> {
        let session = self.open_session()?;
        if session.quantity.is_some() {
            return Err(ContainerMenuError::QuantityOpen);
        }
        let focus = session.focus;
        if self.pane_lens(session)[focus.index()] == 0 {
            return Err(ContainerMenuError::EmptyPane(focus));
        }
        let stack = self
            .selected_stack(session, focus)
            .ok_or(ContainerMenuError::NoSelection(focus))?;
        Ok((focus, stack.id, stack.count))
    }

    /// Moves the quantity menu's count by `step`; true when it changed.
    pub fn adjust_container_menu_quantity(&mut self, step: i64) -> bool {
        self.session_mut(|session| {
            let Some(prompt) = session.quantity.as_mut() else {
                return false;
            };
            let before = prompt.quantity.value();
            prompt.quantity.jump(step);
            prompt.quantity.value() != before
        })
        .unwrap_or(false)
    }

    /// Moves the quantity menu's count of its stack to the other side and closes the menu. On
    /// `Err` the menu stays open and nothing moved.
    pub fn accept_container_menu_quantity(&mut self) -> Result<Transfer, ContainerMenuError> {
        let prompt = self
            .open_session()?
            .quantity
            .ok_or(ContainerMenuError::NoQuantity)?;
        let transfer = self.move_container_menu_units(
            prompt.pane,
            prompt.quantity.item,
            prompt.quantity.value(),
        )?;
        self.session_mut(|session| session.quantity = None);
        Ok(transfer)
    }

    /// Closes the quantity menu without moving anything; false when it was not open.
    pub fn cancel_container_menu_quantity(&mut self) -> bool {
        self.session_mut(|session| session.quantity.take().is_some())
            .unwrap_or(false)
    }

    /// Takes every stack of the container, each whole and on its own: a stack that cannot move
    /// stays and is logged, the others move. A container with its own take-all sound moves them
    /// with [`InventoryEvent::TakenAll`], whose sound is that one; else each is an ordinary take
    /// with its pick-up sound. Measured in the original, job 20261214-1809-cl_xfer_click: no
    /// question is asked (part `cl_xfer_takeall`, frame `all_b`), and the stacks the container
    /// pane's filter hides move as well (part `cl_xfer_takeall_filter`, frames `all_b` to
    /// `all_d`). Assumption, unmeasured, pending vanilla capture: the record's sound stands for
    /// the stacks' own.
    pub fn take_all_from_container_menu(&mut self) -> Result<TakeAll, ContainerMenuError> {
        let session = self.open_session()?;
        if session.quantity.is_some() {
            return Err(ContainerMenuError::QuantityOpen);
        }
        let ref_key = session.ref_key.clone();
        let quiet = session.take_all_sound.is_some();
        let stacks: Vec<(ItemId, u32)> =
            self.containers
                .filled(&ref_key)
                .map_or_else(Vec::new, |contents| {
                    contents
                        .items
                        .iter()
                        .map(|stack| (stack.id, stack.count))
                        .collect()
                });
        if stacks.is_empty() {
            return Err(ContainerMenuError::EmptyPane(Pane::Container));
        }
        let mut moved = 0;
        for (item, count) in stacks {
            let result = if quiet {
                self.take_stack_as(&ref_key, item, count, |form_key, count| {
                    InventoryEvent::TakenAll { form_key, count }
                })
            } else {
                self.take_stack(&ref_key, item, count)
            };
            match result {
                Ok(()) => moved += 1,
                Err(error) => tracing::warn!("take all of {ref_key}: a stack stays: {error}"),
            }
        }
        self.settle_container_menu();
        Ok(TakeAll { moved })
    }

    /// Moves `count` units of the stack `item` listed in `pane` to the other side, with the
    /// stack's own data (see [`Inventory::add_moved`]): stored units leave the player as dropped
    /// ones do, unequipped and without a favourite slot, and a key stays with the player
    /// ([`KEYS_STAY_WITH_THE_PLAYER`]). Each pane's selection stays on its row, or the last one
    /// when the bottom stack went, a pane left without stacks of its filter goes back to the
    /// filter it started on, and the focus moves off a pane left empty. On `Err` nothing changed.
    fn move_container_menu_units(
        &mut self,
        pane: Pane,
        item: ItemId,
        count: u32,
    ) -> Result<Transfer, ContainerMenuError> {
        let ref_key = self.open_session()?.ref_key.clone();
        let transfer = match pane {
            Pane::Container => {
                self.take_stack(&ref_key, item, count)?;
                Transfer::Took
            }
            Pane::Player => {
                self.store_stack(&ref_key, item, count)?;
                Transfer::Stored
            }
        };
        self.settle_container_menu();
        Ok(transfer)
    }

    /// Moves `count` units of the player's stack `item` into the container `ref_key`, with its
    /// event. The units leave the inventory as a drop takes them, so an emptied stack takes its
    /// equipped state and favourite slot along.
    fn store_stack(
        &mut self,
        ref_key: &str,
        item: ItemId,
        count: u32,
    ) -> Result<(), ContainerMenuError> {
        let stack = self
            .pipboy
            .inventory
            .item(item)
            .ok_or(ContainerMenuError::EmptyPane(Pane::Player))?;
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

    /// Keeps each pane on a filter that lists stacks, its selection on one of its rows and the
    /// focus off an empty pane. A pane whose filter lists nothing any more moves on to the next
    /// filter that lists stacks, as the movie's `ValidateListHighlight` steps it one filter on
    /// (`ContainerMenu.ValidateListHighlight#changeItemFilter(1)` 1), and selects none; the focus
    /// stays. Measured in the original, job 20261214-1809-cl_xfer_click, part `cl_xfer_filter`,
    /// frames `tf_take_a`, `tf_take_b`: the container's only weapon taken under the weapons filter,
    /// its list showed the aid filter's one stack with no selection bar, its header kept the
    /// arrows. Assumption, unmeasured: the player's pane does the same, and a pane left without
    /// any stack goes back to the filter it starts on, the movie's
    /// `ContainerMenu.ValidateListHighlight#uiContainerFilterIndex=` 0.
    fn settle_container_menu(&mut self) {
        let Some(session) = self.container_menu.as_ref() else {
            return;
        };
        let start = self.container_menu_rules.start_filters;
        let lens = self.pane_lens(session);
        let filter_lens =
            [Pane::Player, Pane::Container].map(|pane| self.filter_lens(session, pane));
        self.session_mut(|session| {
            for (index, pane) in session.panes.iter_mut().enumerate() {
                if lens[index] > 0 {
                    continue;
                }
                match next_listing_filter(pane.filter, 1, &filter_lens[index]) {
                    Some(filter) => {
                        pane.filter = filter;
                        pane.selected = None;
                    }
                    None => pane.filter = start[index],
                }
            }
        });
        self.settle_focus();
    }

    /// Keeps each pane's selection on one of its rows and the focus off an empty pane.
    /// Assumption, unmeasured, pending vanilla capture: a pane the focus moves to this way selects
    /// the row it selected when it last had the focus, and the move plays no pane-switch sound;
    /// the document's `ValidateListHighlight` names no sound and does not show whether it
    /// switches lists through `SwitchLists` or the `SwitchTo*List` functions that play one.
    fn settle_focus(&mut self) {
        let Some(session) = self.container_menu.as_ref() else {
            return;
        };
        let lens = self.pane_lens(session);
        self.session_mut(|session| {
            for (pane, len) in session.panes.iter_mut().zip(lens) {
                pane.selected = pane.selected.map(|row| row.min(len.saturating_sub(1)));
            }
            session.focus = settled_focus(session.focus, lens);
        });
    }

    fn select_in_pane(&mut self, pane: Pane, row: usize) -> bool {
        self.session_mut(|session| {
            let selected = &mut session.panes[pane.index()].selected;
            let moved = *selected != Some(row);
            *selected = Some(row);
            moved
        })
        .unwrap_or(false)
    }

    fn open_session(&self) -> Result<&ContainerMenuSession, ContainerMenuError> {
        self.container_menu
            .as_ref()
            .ok_or(ContainerMenuError::NotOpen)
    }

    /// The open session while its lists take input: not while the quantity menu is open.
    fn list_session(&self) -> Option<&ContainerMenuSession> {
        self.container_menu
            .as_ref()
            .filter(|session| session.quantity.is_none())
    }

    fn session_mut<R>(&mut self, change: impl FnOnce(&mut ContainerMenuSession) -> R) -> Option<R> {
        self.container_menu.as_mut().map(change)
    }

    /// What `pane` lists from; a container never filled holds nothing.
    fn pane_inventory(&self, session: &ContainerMenuSession, pane: Pane) -> Option<&Inventory> {
        match pane {
            Pane::Player => Some(&self.pipboy.inventory),
            Pane::Container => self.containers.filled(&session.ref_key),
        }
    }

    fn listed_panes(&self, session: &ContainerMenuSession) -> [Vec<&InventoryItem>; 2] {
        let rules = &self.container_menu_rules;
        [Pane::Player, Pane::Container].map(|pane| {
            self.pane_inventory(session, pane)
                .map_or_else(Vec::new, |inventory| {
                    listed(inventory, rules, session.panes[pane.index()].shown())
                })
        })
    }

    /// How many stacks `pane` lists on each filter, by filter.
    fn filter_lens(&self, session: &ContainerMenuSession, pane: Pane) -> Vec<usize> {
        let inventory = self.pane_inventory(session, pane);
        self.container_menu_rules
            .filters
            .iter()
            .map(|shows| {
                inventory.map_or(0, |inventory| {
                    inventory
                        .items
                        .iter()
                        .filter(|stack| shows.contains(stack.category))
                        .count()
                })
            })
            .collect()
    }

    fn selected_stack(&self, session: &ContainerMenuSession, pane: Pane) -> Option<&InventoryItem> {
        self.listed_panes(session)[pane.index()]
            .get(session.panes[pane.index()].selected?)
            .copied()
    }

    /// How many stacks each pane lists, by [`Pane::index`].
    fn pane_lens(&self, session: &ContainerMenuSession) -> [usize; 2] {
        self.listed_panes(session).map(|stacks| stacks.len())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::sim::containers::{
        ContainerCatalog, ContainerDefinition, ContainerEntry, ContainerStore,
    };
    use crate::sim::inventory::{FavouriteSlot, ItemDetails};
    use crate::sim::pipboy::test_support::definition;
    use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyAction, PipBoyCatalog};
    use crate::sim::quick_loot::AimedContainer;
    use crate::sim::test_world::world_with;

    const BIN: &str = "0C2001:Test.esm";
    pub(crate) const BIN_REF: &str = "0C2F01:Test.esm";
    pub(crate) const GIZMO: &str = "0AC001:Test.esm";
    pub(crate) const SPROCKET: &str = "0AC002:Test.esm";
    const COIL: &str = "0AC003:Test.esm";
    pub(crate) const PISTOL: &str = "0AC004:Test.esm";
    const UNKNOWN: &str = "0AC0FF:Test.esm";
    const BIN_OPENS: &str = "0AD001:Test.esm";
    pub(crate) const BIN_TAKES_ALL: &str = "0AD002:Test.esm";
    /// The test filters: everything, the weapons, the junk.
    const ALL: usize = 0;
    const WEAPONS: usize = 1;
    const JUNK: usize = 2;
    const THRESHOLD: u32 = 5;
    const SMALL_STACK_UNITS: u32 = 1;

    pub(crate) fn entry(item: &str, count: u32) -> ContainerEntry {
        ContainerEntry {
            item: item.to_owned(),
            count,
        }
    }

    fn rules() -> ContainerMenuRules {
        ContainerMenuRules {
            filters: vec![
                CategorySet::ALL,
                CategorySet::of([InventoryCategory::Weapons]),
                CategorySet::of([InventoryCategory::Junk]),
            ],
            start_filters: [ALL, ALL],
            quantity_threshold: THRESHOLD,
            small_stack_units: SMALL_STACK_UNITS,
        }
    }

    /// A world looking into a test bin that holds `entries` and has `take_all_sound`; the player
    /// holds 3 coils. Sprockets are junk, pistols weapons, the rest misc; each unit weighs 2.
    pub(crate) fn world_looking_into_with(
        entries: Vec<ContainerEntry>,
        take_all_sound: Option<&str>,
    ) -> SimWorld {
        let mut sim = world_with(&[]);
        let mut sprocket = definition(SPROCKET, "Quill Sprocket");
        sprocket.category = InventoryCategory::Junk;
        sprocket.details = ItemDetails::Junk(Vec::new());
        let pistol = crate::sim::inventory::ItemDefinition {
            kind: ItemKind::Weapon,
            category: InventoryCategory::Weapons,
            details: crate::sim::pipboy::test_support::weapon("Pistol", 10.0, 1.0).details,
            ..definition(PISTOL, "Pistol")
        };
        sim.set_pipboy_catalog(
            Arc::new(PipBoyCatalog {
                items: vec![
                    definition(GIZMO, "Flux Gizmo"),
                    sprocket,
                    definition(COIL, "Zeta Coil"),
                    pistol,
                ],
                ..PipBoyCatalog::default()
            }),
            MarkerDiscoveryStart::Authored,
        );
        sim.install_containers(ContainerStore::new(
            Arc::new(ContainerCatalog::new([ContainerDefinition {
                form_key: BIN.to_owned(),
                editor_id: None,
                name: Some("Test Bin".to_owned()),
                entries,
                open_sound: Some(BIN_OPENS.to_owned()),
                close_sound: None,
                take_all_sound: take_all_sound.map(str::to_owned),
            }])),
            Arc::default(),
            1,
        ));
        sim.install_container_menu_rules(rules());
        sim.restore_units(COIL, 3).unwrap();
        sim.set_aimed_container(Some(the_bin()));
        sim
    }

    /// The aim at the test bin.
    pub(crate) fn the_bin() -> AimedContainer {
        AimedContainer {
            ref_key: BIN_REF.to_owned(),
            base: BIN.to_owned(),
            stealing: false,
        }
    }

    /// Gives the bin's stack at `index` a record the catalog does not know, so it cannot move.
    pub(crate) fn make_unmovable(sim: &mut SimWorld, index: usize) {
        sim.containers.inventories_mut(BIN_REF).items[index].form_key = Some(UNKNOWN.to_owned());
    }

    fn world_looking_into(entries: Vec<ContainerEntry>) -> SimWorld {
        world_looking_into_with(entries, None)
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

    fn selected(sim: &SimWorld, pane: Pane) -> Option<usize> {
        sim.container_menu().unwrap().selected(pane)
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "compared with what a transfer returns"
    )]
    fn moved(transfer: Transfer) -> Result<TransferOutcome, ContainerMenuError> {
        Ok(TransferOutcome::Moved(transfer))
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
        assert_eq!(
            (menu.filter(Pane::Player), menu.filter(Pane::Container)),
            (ALL, ALL)
        );
    }

    #[test]
    fn the_screen_shows_whether_taking_from_its_container_is_stealing() {
        for stealing in [false, true] {
            let mut sim = world_looking_into(vec![entry(GIZMO, 4)]);
            sim.set_aimed_container(None);
            sim.set_aimed_container(Some(AimedContainer {
                ref_key: BIN_REF.to_owned(),
                base: BIN.to_owned(),
                stealing,
            }));
            sim.open_container_menu().unwrap();

            assert_eq!(sim.container_menu().unwrap().stealing, stealing);
        }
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
    fn the_pipboy_and_the_container_screen_do_not_open_over_each_other() {
        let mut sim = open_on_bin();
        sim.apply(crate::sim::SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(sim.open_menu(), Some(Menu::Container));

        let mut sim = world_looking_into(vec![entry(GIZMO, 1)]);
        sim.apply(crate::sim::SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(
            sim.open_container_menu(),
            Err(ContainerMenuError::MenuOpen(Menu::PipBoy))
        );
        assert!(sim.container_menu().is_none());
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
    fn the_open_screen_lets_no_world_time_pass_and_a_closed_one_all_of_it() {
        let mut sim = world_looking_into(vec![entry(GIZMO, 1)]);
        assert_eq!(sim.world_dt(0.5), 0.5);

        sim.open_container_menu().unwrap();
        assert_eq!(sim.world_dt(0.5), 0.0);

        sim.close_container_menu();
        assert_eq!(sim.world_dt(0.5), 0.5);
    }

    #[test]
    fn an_empty_container_opens_with_the_player_focused() {
        let sim = open_on(vec![]);

        assert_eq!(focus(&sim), Pane::Player);
        assert_eq!(names(&sim, Pane::Container), []);
    }

    #[test]
    fn both_lists_show_their_stacks_in_the_default_sort_order_not_in_store_order() {
        let mut sim = open_on(vec![entry(SPROCKET, 1), entry(GIZMO, 2)]);

        assert_eq!(
            names(&sim, Pane::Container),
            [stack("Flux Gizmo", 2), stack("Quill Sprocket", 1)]
        );
        sim.transfer_container_menu_selection().unwrap();
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Flux Gizmo", 2), stack("Zeta Coil", 3)],
            "a taken stack takes its place in the order"
        );
    }

    #[test]
    fn taking_moves_the_whole_selected_stack_to_the_player_with_an_added_event() {
        let mut sim = open_on_bin();
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Took)
        );

        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Flux Gizmo", 4), stack("Zeta Coil", 3)]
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
    fn storing_a_stack_up_to_the_threshold_moves_the_small_stack_units_with_a_stored_event() {
        let mut sim = open_on_bin();
        assert!(sim.point_container_menu_at(Pane::Player, 0));
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Stored)
        );

        assert_eq!(
            names(&sim, Pane::Container),
            [
                stack("Flux Gizmo", 4),
                stack("Quill Sprocket", 1),
                stack("Zeta Coil", SMALL_STACK_UNITS)
            ]
        );
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Zeta Coil", 3 - SMALL_STACK_UNITS)]
        );
        assert_eq!(
            selected(&sim, Pane::Player),
            Some(0),
            "the row stays selected"
        );
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Stored {
                form_key: COIL.to_owned(),
                count: SMALL_STACK_UNITS
            }]
        );
    }

    #[test]
    fn the_carried_weight_follows_every_take_and_store() {
        let mut sim = open_on_bin();
        let weight = |sim: &SimWorld| sim.container_menu().unwrap().carried_weight;
        assert_eq!(weight(&sim), 6.0);

        sim.transfer_container_menu_selection().unwrap();
        assert_eq!(weight(&sim), 14.0, "four gizmos of 2 joined");

        sim.point_container_menu_at(Pane::Player, 0);
        sim.move_container_menu_selection(1);
        sim.transfer_container_menu_selection().unwrap();
        assert_eq!(weight(&sim), 12.0, "one coil of 2 left");
    }

    #[test]
    fn a_stored_stack_keeps_its_own_data_but_arrives_unequipped_without_a_favourite_slot() {
        let mut sim = open_on_bin();
        let coil = &mut sim.pipboy.inventory.items[0];
        coil.count = 1;
        coil.equipped = true;
        coil.favourite = Some(FavouriteSlot(4));
        coil.legendary = true;
        coil.details = ItemDetails::Mod;
        sim.point_container_menu_at(Pane::Player, 0);

        sim.transfer_container_menu_selection().unwrap();

        let menu = sim.container_menu().unwrap();
        let stored = menu.stacks(Pane::Container)[2];
        assert_eq!((stored.name.as_str(), stored.count), ("Zeta Coil", 1));
        assert!(stored.legendary);
        assert_eq!(stored.details, ItemDetails::Mod);
        assert!(!stored.equipped);
        assert_eq!(stored.favourite, None);
        assert!(
            menu.stacks(Pane::Player).is_empty(),
            "the slot left with the stack"
        );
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
        sim.point_container_menu_at(Pane::Player, 0);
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

        assert_eq!(selected(&sim, Pane::Container), Some(0));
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
    fn pointing_moves_the_focus_only_to_a_pane_with_stacks() {
        let mut sim = open_on(vec![entry(GIZMO, 1)]);
        sim.pipboy.inventory.items[0].count = 1;
        assert!(
            !sim.point_container_menu_at(Pane::Container, 0),
            "focused already"
        );
        assert!(sim.point_container_menu_at(Pane::Player, 0));
        assert_eq!(focus(&sim), Pane::Player);

        sim.transfer_container_menu_selection().unwrap();
        assert_eq!(names(&sim, Pane::Player), []);
        assert_eq!(focus(&sim), Pane::Container);
        assert!(!sim.point_container_menu_at(Pane::Player, 0));
        assert_eq!(focus(&sim), Pane::Container);
    }

    #[test]
    fn moves_stop_at_both_ends_of_the_focused_pane() {
        let mut sim = open_on_bin();

        assert!(sim.move_container_menu_selection(5));
        assert_eq!(selected(&sim, Pane::Container), Some(1));
        assert!(!sim.move_container_menu_selection(1), "no wrap");
        sim.point_container_menu_at(Pane::Player, 0);
        assert_eq!(selected(&sim, Pane::Player), Some(0));
        assert!(!sim.move_container_menu_selection(-1), "no wrap");
    }

    #[test]
    fn only_the_focused_pane_has_a_selection_and_pointing_selects_the_row_pointed_at() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(SPROCKET, 1), entry(PISTOL, 1)]);
        sim.restore_units(GIZMO, 1).unwrap();
        sim.move_container_menu_selection(2);
        assert_eq!(selected(&sim, Pane::Player), None);

        assert!(sim.point_container_menu_at(Pane::Player, 1));
        assert_eq!(selected(&sim, Pane::Container), None);
        assert_eq!(selected(&sim, Pane::Player), Some(1));
        let menu = sim.container_menu().unwrap();
        assert_eq!(menu.selected_stack(Pane::Container), None);

        assert!(sim.point_container_menu_at(Pane::Container, 1));
        assert_eq!(
            selected(&sim, Pane::Container),
            Some(1),
            "not the row it left"
        );
        assert_eq!(selected(&sim, Pane::Player), None);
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
        assert_eq!(selected(&sim, Pane::Container), Some(1));
    }

    #[test]
    fn a_stack_the_container_cannot_take_stays_with_the_player() {
        let mut sim = open_on_bin();
        sim.point_container_menu_at(Pane::Player, 0);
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
        assert!(!sim.point_container_menu_at(Pane::Player, 0));
        assert!(!sim.cycle_container_menu_filter(1));
        assert!(!sim.cycle_container_menu_sort());
        assert!(!sim.adjust_container_menu_quantity(1));
        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::NotOpen)
        );
        assert_eq!(
            sim.take_all_from_container_menu(),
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

    #[test]
    fn a_filter_shows_only_its_categories_and_cycling_wraps_and_clamps_the_selection() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(SPROCKET, 1), entry(PISTOL, 1)]);
        sim.move_container_menu_selection(2);

        assert!(sim.cycle_container_menu_filter(1));
        assert_eq!(
            sim.container_menu().unwrap().filter(Pane::Container),
            WEAPONS
        );
        assert_eq!(names(&sim, Pane::Container), [stack("Pistol", 1)]);
        assert_eq!(selected(&sim, Pane::Container), Some(0));

        assert!(sim.cycle_container_menu_filter(-2));
        assert_eq!(sim.container_menu().unwrap().filter(Pane::Container), JUNK);
        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Zeta Coil", 3)],
            "the other pane keeps its filter"
        );
    }

    #[test]
    fn the_next_listing_filter_passes_over_empty_ones_either_way_and_wraps() {
        let lens = [3, 0, 2, 0];

        assert_eq!(next_listing_filter(0, 1, &lens), Some(2));
        assert_eq!(next_listing_filter(2, 1, &lens), Some(0));
        assert_eq!(next_listing_filter(0, -1, &lens), Some(2));
        assert_eq!(next_listing_filter(1, -1, &lens), Some(0));
        assert_eq!(
            next_listing_filter(0, 1, &[3, 0, 0]),
            Some(0),
            "itself last"
        );
        assert_eq!(next_listing_filter(1, 1, &[0, 0, 0]), None);
    }

    #[test]
    fn cycling_passes_over_the_filters_that_list_nothing() {
        let mut sim = open_on(vec![entry(SPROCKET, 1)]);
        let filter = |sim: &SimWorld| sim.container_menu().unwrap().filter(Pane::Container);

        assert!(sim.cycle_container_menu_filter(1));
        assert_eq!(filter(&sim), JUNK, "the weapons list nothing");
        assert!(sim.cycle_container_menu_filter(-1));
        assert_eq!(filter(&sim), ALL);
        assert!(sim.cycle_container_menu_filter(-1));
        assert_eq!(filter(&sim), JUNK);
    }

    #[test]
    fn a_pane_listing_nothing_keeps_its_filter() {
        let mut sim = open_on(vec![]);
        sim.pipboy.inventory.items.clear();

        assert_eq!(focus(&sim), Pane::Player);
        assert!(!sim.cycle_container_menu_filter(1));
        assert_eq!(sim.container_menu().unwrap().filter(Pane::Player), ALL);
    }

    #[test]
    fn a_filter_change_keeps_the_selected_row_or_the_last_of_a_shorter_list() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(PISTOL, 1), entry(SPROCKET, 1)]);
        sim.containers.inventories_mut(BIN_REF).items[0].category = InventoryCategory::Weapons;
        sim.move_container_menu_selection(1);

        assert!(sim.cycle_container_menu_filter(1));
        assert_eq!(
            names(&sim, Pane::Container),
            [stack("Flux Gizmo", 1), stack("Pistol", 1)]
        );
        assert_eq!(selected(&sim, Pane::Container), Some(1), "kept");

        assert!(sim.cycle_container_menu_filter(1));
        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(selected(&sim, Pane::Container), Some(0), "clamped");
    }

    /// The bin of a gizmo, a pistol and a sprocket on the weapons filter, its pistol taken.
    fn bin_emptied_under_the_weapons_filter() -> SimWorld {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(PISTOL, 1), entry(SPROCKET, 1)]);
        sim.cycle_container_menu_filter(1);
        sim.transfer_container_menu_selection().unwrap();
        sim
    }

    #[test]
    fn a_filter_emptied_by_a_transfer_moves_on_to_the_next_listing_one_selecting_none() {
        let mut sim = bin_emptied_under_the_weapons_filter();

        let menu = sim.container_menu().unwrap();
        assert_eq!(menu.filter(Pane::Container), JUNK);
        assert_eq!(menu.focus, Pane::Container);
        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(selected(&sim, Pane::Container), None);
        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::NoSelection(Pane::Container))
        );
        assert!(!sim.move_container_menu_selection(-1), "up selects nothing");
        assert!(sim.move_container_menu_selection(1));
        assert_eq!(selected(&sim, Pane::Container), Some(0));
    }

    #[test]
    fn a_filter_change_from_no_selection_selects_the_first_row() {
        let mut sim = bin_emptied_under_the_weapons_filter();

        assert!(sim.cycle_container_menu_filter(1));

        assert_eq!(sim.container_menu().unwrap().filter(Pane::Container), ALL);
        assert_eq!(selected(&sim, Pane::Container), Some(0));
    }

    #[test]
    fn a_pane_left_without_any_stack_goes_back_to_its_start_filter_and_gives_up_the_focus() {
        let mut sim = open_on(vec![entry(PISTOL, 1)]);
        sim.cycle_container_menu_filter(1);

        sim.transfer_container_menu_selection().unwrap();

        let menu = sim.container_menu().unwrap();
        assert_eq!(menu.filter(Pane::Container), ALL);
        assert_eq!(menu.focus, Pane::Player);
    }

    #[test]
    fn sorting_cycles_the_focused_panes_modes_in_the_pipboy_order_and_leaves_the_other_pane() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(PISTOL, 1)]);

        assert!(sim.cycle_container_menu_sort());
        let menu = sim.container_menu().unwrap();
        assert_eq!(menu.sort(Pane::Container), SortMode::Damage);
        assert_eq!(menu.sort(Pane::Player), SortMode::Alphabetical);
        assert_eq!(
            names(&sim, Pane::Container),
            [stack("Pistol", 1), stack("Flux Gizmo", 1)]
        );

        assert!(sim.cycle_container_menu_sort());
        assert_eq!(
            sim.container_menu().unwrap().sort(Pane::Container),
            SortMode::RateOfFire
        );
    }

    #[test]
    fn a_list_offers_every_mode_its_categories_offer_in_the_pipboy_order() {
        assert_eq!(CategorySet::ALL.sort_modes(), SortMode::ALL);
        assert_eq!(
            CategorySet::of([InventoryCategory::Weapons]).sort_modes(),
            SortMode::ALL
        );
        assert_eq!(
            CategorySet::of([InventoryCategory::Junk]).sort_modes(),
            InventoryCategory::Junk.sort_modes()
        );
        assert_eq!(
            CategorySet::default().sort_modes(),
            [SortMode::Alphabetical]
        );
    }

    #[test]
    fn each_filter_keeps_its_own_sort_mode() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(PISTOL, 1)]);
        let sort = |sim: &SimWorld| sim.container_menu().unwrap().sort(Pane::Container);
        sim.cycle_container_menu_sort();

        sim.cycle_container_menu_filter(1);
        assert_eq!(sort(&sim), SortMode::Alphabetical, "the weapons' own");
        sim.cycle_container_menu_filter(-1);
        assert_eq!(sort(&sim), SortMode::Damage, "the first filter's, kept");
    }

    #[test]
    fn on_the_players_pane_a_stack_above_the_threshold_asks_how_many_from_the_whole_stack() {
        let mut sim = open_on_bin();
        sim.restore_units(GIZMO, THRESHOLD + 1).unwrap();
        sim.point_container_menu_at(Pane::Player, 0);

        assert_eq!(
            sim.transfer_container_menu_selection(),
            Ok(TransferOutcome::AskedQuantity)
        );

        let prompt = sim.container_menu().unwrap().quantity.unwrap();
        assert_eq!(prompt.pane, Pane::Player);
        assert_eq!((prompt.quantity.value(), prompt.quantity.max()), (6, 6));
        assert_eq!(names(&sim, Pane::Player)[0], stack("Flux Gizmo", 6));
    }

    #[test]
    fn on_the_players_pane_a_stack_of_the_threshold_moves_without_asking() {
        let mut sim = open_on_bin();
        sim.restore_units(GIZMO, THRESHOLD).unwrap();
        sim.point_container_menu_at(Pane::Player, 0);

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Stored)
        );
        assert_eq!(
            names(&sim, Pane::Player)[0],
            stack("Flux Gizmo", THRESHOLD - SMALL_STACK_UNITS)
        );
    }

    #[test]
    fn taking_moves_the_whole_stack_whatever_its_size_without_asking() {
        let mut sim = open_on(vec![entry(GIZMO, 40), entry(SPROCKET, 1)]);
        sim.drain_inventory_events();

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Took)
        );

        assert_eq!(sim.container_menu().unwrap().quantity, None);
        assert_eq!(names(&sim, Pane::Container), [stack("Quill Sprocket", 1)]);
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Added {
                form_key: GIZMO.to_owned(),
                count: 40
            }]
        );
    }

    #[test]
    fn the_quantity_menu_moves_its_count_and_holds_the_lists_while_open() {
        let mut sim = open_on(vec![entry(SPROCKET, 1)]);
        sim.restore_units(GIZMO, 9).unwrap();
        sim.point_container_menu_at(Pane::Player, 0);
        sim.transfer_container_menu_selection().unwrap();
        sim.drain_inventory_events();

        assert!(
            !sim.adjust_container_menu_quantity(5),
            "it opens at the whole stack, no more"
        );
        assert!(sim.adjust_container_menu_quantity(-3));
        assert!(sim.adjust_container_menu_quantity(1));
        assert!(!sim.move_container_menu_selection(1));
        assert!(!sim.point_container_menu_at(Pane::Container, 0));
        assert!(!sim.cycle_container_menu_filter(1));
        assert_eq!(
            sim.transfer_container_menu_selection(),
            Err(ContainerMenuError::QuantityOpen)
        );

        assert_eq!(sim.accept_container_menu_quantity(), Ok(Transfer::Stored));

        assert_eq!(sim.container_menu().unwrap().quantity, None);
        assert_eq!(
            names(&sim, Pane::Player),
            [stack("Flux Gizmo", 2), stack("Zeta Coil", 3)]
        );
        assert_eq!(
            names(&sim, Pane::Container),
            [stack("Flux Gizmo", 7), stack("Quill Sprocket", 1)]
        );
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::Stored {
                form_key: GIZMO.to_owned(),
                count: 7
            }]
        );
    }

    #[test]
    fn cancelling_the_quantity_menu_moves_nothing() {
        let mut sim = open_on(vec![]);
        sim.restore_units(GIZMO, 9).unwrap();
        sim.transfer_container_menu_selection().unwrap();
        sim.drain_inventory_events();

        assert!(sim.cancel_container_menu_quantity());
        assert!(!sim.cancel_container_menu_quantity());
        assert_eq!(
            sim.accept_container_menu_quantity(),
            Err(ContainerMenuError::NoQuantity)
        );
        assert_eq!(names(&sim, Pane::Player)[0], stack("Flux Gizmo", 9));
        assert_eq!(names(&sim, Pane::Container), []);
        assert_eq!(sim.drain_inventory_events(), []);
    }

    #[test]
    fn take_all_moves_every_stack_with_ordinary_takes_when_the_record_has_no_sound() {
        let mut sim = open_on_bin();
        sim.drain_inventory_events();

        assert_eq!(sim.take_all_from_container_menu(), Ok(TakeAll { moved: 2 }));

        assert_eq!(names(&sim, Pane::Container), []);
        assert_eq!(focus(&sim), Pane::Player);
        assert_eq!(
            sim.drain_inventory_events(),
            [
                InventoryEvent::Added {
                    form_key: GIZMO.to_owned(),
                    count: 4
                },
                InventoryEvent::Added {
                    form_key: SPROCKET.to_owned(),
                    count: 1
                }
            ]
        );
    }

    #[test]
    fn take_all_of_a_container_with_its_own_sound_moves_quietly_and_leaves_what_cannot_move() {
        let mut sim = world_looking_into_with(
            vec![entry(GIZMO, 4), entry(SPROCKET, 1)],
            Some(BIN_TAKES_ALL),
        );
        sim.open_container_menu().unwrap();
        sim.containers.inventories_mut(BIN_REF).items[0].form_key = Some(UNKNOWN.to_owned());
        sim.drain_inventory_events();

        assert_eq!(
            sim.container_menu().unwrap().take_all_sound,
            Some(BIN_TAKES_ALL)
        );
        assert_eq!(sim.take_all_from_container_menu(), Ok(TakeAll { moved: 1 }));

        assert_eq!(names(&sim, Pane::Container), [stack("Flux Gizmo", 4)]);
        assert_eq!(
            sim.drain_inventory_events(),
            [InventoryEvent::TakenAll {
                form_key: SPROCKET.to_owned(),
                count: 1
            }]
        );
        assert_eq!(sim.take_all_from_container_menu(), Ok(TakeAll { moved: 0 }));
    }

    #[test]
    fn take_all_under_a_filter_takes_the_stacks_the_filter_hides_too() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(SPROCKET, 1), entry(PISTOL, 1)]);
        sim.cycle_container_menu_filter(1);
        assert_eq!(names(&sim, Pane::Container), [stack("Pistol", 1)]);

        assert_eq!(sim.take_all_from_container_menu(), Ok(TakeAll { moved: 3 }));
        assert_eq!(sim.containers.filled(BIN_REF).unwrap().items, []);
        assert_eq!(
            names(&sim, Pane::Player),
            [
                stack("Flux Gizmo", 1),
                stack("Pistol", 1),
                stack("Quill Sprocket", 1),
                stack("Zeta Coil", 3)
            ]
        );
    }

    /// The bin holding one pistol, taken and equipped by the player.
    fn holding_an_equipped_pistol(entries: Vec<ContainerEntry>) -> SimWorld {
        let mut sim = open_on(entries);
        sim.restore_units(PISTOL, 1).unwrap();
        let pistol = sim
            .pipboy
            .inventory
            .items
            .iter()
            .find(|stack| stack.form_key.as_deref() == Some(PISTOL))
            .unwrap()
            .id;
        sim.apply_pipboy(PipBoyAction::Equip(pistol));
        sim
    }

    fn pistols(inventory: &Inventory) -> Vec<(u32, bool)> {
        inventory
            .items
            .iter()
            .filter(|stack| stack.form_key.as_deref() == Some(PISTOL))
            .map(|stack| (stack.count, stack.equipped))
            .collect()
    }

    #[test]
    fn storing_an_equipped_stack_whole_leaves_the_player_nothing_equipped() {
        let mut sim = holding_an_equipped_pistol(vec![entry(GIZMO, 1)]);
        sim.point_container_menu_at(Pane::Player, 0);
        assert_eq!(pistols(&sim.pipboy.inventory), [(1, true)]);

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Stored)
        );

        assert_eq!(pistols(&sim.pipboy.inventory), []);
        assert!(sim.pipboy.inventory.items.iter().all(|item| !item.equipped));
        assert_eq!(
            pistols(sim.containers.filled(BIN_REF).unwrap()),
            [(1, false)]
        );
    }

    #[test]
    fn a_taken_stack_joins_the_players_equipped_stack_of_its_record_as_a_pick_up_does() {
        let mut sim = holding_an_equipped_pistol(vec![entry(PISTOL, 2)]);

        assert_eq!(
            sim.transfer_container_menu_selection(),
            moved(Transfer::Took)
        );

        assert_eq!(pistols(&sim.pipboy.inventory), [(3, true)]);
    }

    #[test]
    fn after_a_sort_change_the_selection_keeps_its_row_on_the_stack_now_there() {
        let mut sim = open_on(vec![entry(GIZMO, 1), entry(PISTOL, 1), entry(SPROCKET, 1)]);
        let selected_name = |sim: &SimWorld| {
            sim.container_menu()
                .unwrap()
                .selected_stack(Pane::Container)
                .unwrap()
                .name
                .clone()
        };
        assert_eq!(selected_name(&sim), "Flux Gizmo");

        assert!(sim.cycle_container_menu_sort());

        assert_eq!(selected(&sim, Pane::Container), Some(0));
        assert_eq!(selected_name(&sim), "Pistol", "the damage order's first");
    }
}
