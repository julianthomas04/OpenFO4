//! What the container screen's keys and wheel do. The keys of its hints are the PC keys the
//! movie's hint definitions name; the rest lives in the named tables below, each marked measured
//! in the original or not. The quantity menu, while open, takes the keys of its own table. No
//! key switches panes: the panes take the focus from the pointer (`ItemList::mouse_over`) and
//! when the focused list empties; no keyboard key tried switched panes in the original (measured,
//! job 20261214-0953-cl_xfer_keys).

use winit::keyboard::KeyCode;

use super::hints::{HintLayout, HintRole};
use crate::sim::container_menu::Pane;
use crate::sim::inventory::ItemId;

/// What the screen asks of the sim, the sounds and the lid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenAction {
    /// Move the focused pane's selection by this many stacks down (negative: up).
    Move(i32),
    /// The pointer rests on a row of a pane.
    PointAt(Pane, usize),
    /// Take or store the selected stack, or ask how many of it.
    Transfer,
    TakeAll,
    /// Move the focused pane this many filters on (negative: back).
    CycleFilter(i32),
    Sort,
    /// Change the quantity menu's count by this much.
    Quantity(i64),
    AcceptQuantity,
    CancelQuantity,
    Close,
    /// A hint whose function is not built: its key does nothing.
    Inactive(HintRole),
}

/// Keys the movie leaves to the list it focuses: up and down move the selection. Measured in the
/// original, job 20261214-0953-cl_xfer_keys: the up arrow and W move it one row up, the down
/// arrow and S one row down, Page Up and Page Down do nothing. Assumption, unmeasured: a held key
/// repeats.
const SELECTION_KEYS: [(KeyCode, i32); 4] = [
    (KeyCode::ArrowUp, -1),
    (KeyCode::KeyW, -1),
    (KeyCode::ArrowDown, 1),
    (KeyCode::KeyS, 1),
];

/// Keys that move the focused pane to its previous and next filter; the movie's `onKeyUp` moves
/// the filter, so they act when released. Measured in the original, job
/// 20261214-0953-cl_xfer_keys: the left arrow and A move it back, the right arrow and D on, Q
/// does nothing.
const FILTER_KEYS: [(KeyCode, i32); 4] = [
    (KeyCode::ArrowLeft, -1),
    (KeyCode::KeyA, -1),
    (KeyCode::ArrowRight, 1),
    (KeyCode::KeyD, 1),
];

/// Keys that press the selected row as the accept hint's key does. Measured in the original: E
/// moved a container stack of 6 at once (job 20261214-0953-cl_xfer_keys), as Enter moves every
/// container stack, and opened the quantity menu on a player's stack of 67 as Enter does on a
/// player stack above the threshold (job 20261214-1809-cl_xfer_click, part `cl_xfer_qty40`,
/// frames `qs_accept_a`, `qs_accept_b`).
const ITEM_PRESS_KEYS: [KeyCode; 1] = [KeyCode::KeyE];

/// Keys that change the quantity menu's count while it is open. Assumption, unmeasured, pending
/// vanilla capture: the menu's `onKeyDown` steps the count by one either way but its key codes are
/// not in the layout document, so the left and right keys of the screen, the arrows and A and D,
/// do; and a held key repeats at the system's key repeat, since the speed-up of a held key the
/// menu keeps in `SCROLL_STARTSPEED`, `SCROLL_TIMECOEF` and `SCROLL_MAX` is computed in code the
/// document does not hold.
const QUANTITY_KEYS: [(KeyCode, i64); 4] = [
    (KeyCode::ArrowLeft, -1),
    (KeyCode::KeyA, -1),
    (KeyCode::ArrowRight, 1),
    (KeyCode::KeyD, 1),
];

/// The PC keys the movie spells for controller triggers, which no keyboard key stands for.
/// Measured in the original, job 20261214-0953-cl_xfer_keys: no keyboard key tried switched
/// panes, which the hints with these keys do, and no hint with them showed.
const CONTROLLER_ONLY_KEYS: [&str; 2] = ["LT", "RT"];

/// Whether a hint's PC key names a controller trigger and no keyboard key.
pub fn is_controller_only(pc_key: &str) -> bool {
    CONTROLLER_ONLY_KEYS
        .iter()
        .any(|name| name.eq_ignore_ascii_case(pc_key))
}

/// The keys a hint's PC key, as the movie spells it, stands for.
pub fn key_codes_of(pc_key: &str) -> Option<Vec<KeyCode>> {
    let upper = pc_key.to_ascii_uppercase();
    let code = match upper.as_str() {
        "ENTER" => return Some(vec![KeyCode::Enter, KeyCode::NumpadEnter]),
        "TAB" => KeyCode::Tab,
        "SPACE" => KeyCode::Space,
        "A" => KeyCode::KeyA,
        "B" => KeyCode::KeyB,
        "C" => KeyCode::KeyC,
        "D" => KeyCode::KeyD,
        "E" => KeyCode::KeyE,
        "F" => KeyCode::KeyF,
        "G" => KeyCode::KeyG,
        "H" => KeyCode::KeyH,
        "I" => KeyCode::KeyI,
        "J" => KeyCode::KeyJ,
        "K" => KeyCode::KeyK,
        "L" => KeyCode::KeyL,
        "M" => KeyCode::KeyM,
        "N" => KeyCode::KeyN,
        "O" => KeyCode::KeyO,
        "P" => KeyCode::KeyP,
        "Q" => KeyCode::KeyQ,
        "R" => KeyCode::KeyR,
        "S" => KeyCode::KeyS,
        "T" => KeyCode::KeyT,
        "U" => KeyCode::KeyU,
        "V" => KeyCode::KeyV,
        "W" => KeyCode::KeyW,
        "X" => KeyCode::KeyX,
        "Y" => KeyCode::KeyY,
        "Z" => KeyCode::KeyZ,
        _ => return None,
    };
    Some(vec![code])
}

/// Which key table takes the keys: the lists' or, while it is open, the quantity menu's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    Lists,
    Quantity,
}

impl Table {
    fn taking_keys(quantity_open: bool) -> Self {
        if quantity_open {
            Self::Quantity
        } else {
            Self::Lists
        }
    }
}

/// A key event as the window reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub pressed: bool,
    pub repeat: bool,
    /// Made up by the platform across a focus change.
    pub synthetic: bool,
}

/// What pressing a hint's key does, and in which tables; none for a hint whose key does nothing.
/// The accept hint's key also accepts the open quantity menu: measured in the original, job
/// 20261214-1809-cl_xfer_click, part `cl_xfer_qty40`, frames `qs_enter_a`, `qs_enter_b` (Enter
/// closed the menu open at 67 and moved the 67). Assumption, unmeasured, pending vanilla capture:
/// only the hint keys exit; the movie handles a `Cancel` user event as well, but which PC key
/// raises it is not in the layout document. Inspect opens vanilla's 3D item view, which is not
/// built: its key does nothing. The equip hint's key does nothing in the loot mode: measured in
/// the original, job 20261214-1809-cl_xfer_click, part `cl_xfer_player_keys`, frames `pk_t_a` and
/// `pk_t_b` equal to `pk_weapons` in the lists and the hint bar after T on an unequipped weapon.
fn hint_actions(role: HintRole) -> &'static [(Table, ScreenAction)] {
    match role {
        HintRole::Accept => &[
            (Table::Lists, ScreenAction::Transfer),
            (Table::Quantity, ScreenAction::AcceptQuantity),
        ],
        HintRole::TakeAll => &[(Table::Lists, ScreenAction::TakeAll)],
        HintRole::EquipOrStore => &[],
        HintRole::Sort => &[(Table::Lists, ScreenAction::Sort)],
        HintRole::Exit => &[(Table::Lists, ScreenAction::Close)],
        HintRole::Inspect => &[(Table::Lists, ScreenAction::Inactive(HintRole::Inspect))],
        HintRole::QuantityAccept => &[(Table::Quantity, ScreenAction::AcceptQuantity)],
        HintRole::QuantityCancel => &[(Table::Quantity, ScreenAction::CancelQuantity)],
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BindingError {
    #[error("the hint key '{0}' names no key of the keyboard")]
    UnknownKey(String),
    #[error("{0:?} is bound to two actions")]
    Twice(KeyCode),
}

/// The screen's key tables: one while the lists take input and one while the quantity menu is
/// open.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyBindings {
    lists: Vec<(KeyCode, ScreenAction)>,
    quantity: Vec<(KeyCode, ScreenAction)>,
}

fn bind(
    table: &mut Vec<(KeyCode, ScreenAction)>,
    code: KeyCode,
    action: ScreenAction,
) -> Result<(), BindingError> {
    if table.iter().any(|(bound, _)| *bound == code) {
        return Err(BindingError::Twice(code));
    }
    table.push((code, action));
    Ok(())
}

impl KeyBindings {
    /// The selection, filter, item press and quantity keys and the keys of every hint.
    pub fn resolve(hints: &HintLayout) -> Result<Self, BindingError> {
        let mut lists = Vec::new();
        for (code, step) in SELECTION_KEYS {
            bind(&mut lists, code, ScreenAction::Move(step))?;
        }
        for (code, step) in FILTER_KEYS {
            bind(&mut lists, code, ScreenAction::CycleFilter(step))?;
        }
        for code in ITEM_PRESS_KEYS {
            bind(&mut lists, code, ScreenAction::Transfer)?;
        }
        let mut quantity = Vec::new();
        for (code, step) in QUANTITY_KEYS {
            bind(&mut quantity, code, ScreenAction::Quantity(step))?;
        }
        for hint in hints.hints() {
            let codes = key_codes_of(&hint.pc_key)
                .ok_or_else(|| BindingError::UnknownKey(hint.pc_key.clone()))?;
            for (table, action) in hint_actions(hint.role) {
                let table = match table {
                    Table::Lists => &mut lists,
                    Table::Quantity => &mut quantity,
                };
                for code in &codes {
                    bind(table, *code, *action)?;
                }
            }
        }
        Ok(Self { lists, quantity })
    }

    fn bound(&self, code: KeyCode, table: Table) -> Option<ScreenAction> {
        let table = match table {
            Table::Lists => &self.lists,
            Table::Quantity => &self.quantity,
        };
        table
            .iter()
            .find_map(|(bound, action)| (*bound == code).then_some(*action))
    }
}

/// A filter key acts when released, as the movie's `onKeyUp` moves the filter; every other key
/// when pressed.
fn acts_on_release(action: ScreenAction) -> bool {
    matches!(action, ScreenAction::CycleFilter(_))
}

/// The screen's keys across events: its key tables and the keys whose press reached it, each
/// with the table that took the press. A release or a repeat acts only on a press the screen saw
/// in the table that still takes the keys, so a key held down while the screen opens, or while
/// the quantity menu closes, does nothing while it is held or when it comes up.
#[derive(Debug, Clone)]
pub struct ScreenKeys {
    bindings: KeyBindings,
    held: Vec<(KeyCode, Table)>,
}

impl ScreenKeys {
    pub fn new(bindings: KeyBindings) -> Self {
        Self {
            bindings,
            held: Vec::new(),
        }
    }

    /// Forgets every press, as the screen opens.
    pub fn forget_presses(&mut self) {
        self.held.clear();
    }

    /// The table that took the press of `code`, forgotten with it.
    fn release(&mut self, code: KeyCode) -> Option<Table> {
        let index = self.held.iter().position(|(held, _)| *held == code)?;
        Some(self.held.remove(index).1)
    }

    /// What a key event does with the quantity menu open or not. A made-up event
    /// does nothing; a made-up release only forgets its press. A repeat only moves the selection
    /// or the count, and, as a release, only after a press the screen saw in the table that still
    /// takes the keys.
    pub fn action(&mut self, event: KeyEvent, quantity_open: bool) -> Option<ScreenAction> {
        let table = Table::taking_keys(quantity_open);
        if event.synthetic {
            if !event.pressed {
                self.release(event.code);
            }
            return None;
        }
        if !event.pressed {
            let pressed_in = self.release(event.code)?;
            let action = self.bindings.bound(event.code, table)?;
            return (pressed_in == table && acts_on_release(action)).then_some(action);
        }
        if !event.repeat {
            self.release(event.code);
            self.held.push((event.code, table));
        } else if !self.held.contains(&(event.code, table)) {
            return None;
        }
        let action = self.bindings.bound(event.code, table)?;
        let repeats = matches!(action, ScreenAction::Move(_) | ScreenAction::Quantity(_));
        (!acts_on_release(action) && (!event.repeat || repeats)).then_some(action)
    }
}

/// A row of a pane with the stack it showed when the pointer came to rest on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointedRow {
    pub pane: Pane,
    pub row: usize,
    pub stack: ItemId,
}

impl PointedRow {
    pub fn point_at(self) -> ScreenAction {
        ScreenAction::PointAt(self.pane, self.row)
    }
}

/// The row under the pointer across cursor moves. Assumption, unmeasured, pending vanilla
/// capture (the original's hover was not measured): the pointer points the screen at a row only
/// when it moves into the row, so a move within the row keeps a selection the keys or the wheel
/// set, also after they scrolled another row or stack under the resting pointer; the document's
/// list classes react to the pointer coming over an entry (`ItemList::mouse_over`, the movie's
/// `onListMouseOver`), not to every move over it. While the quantity menu is open the lists take
/// no pointer input; a row the pointer moved into meanwhile counts as entered at its first move
/// once they take it again.
#[derive(Debug, Default)]
pub struct Hover {
    under: Option<PointedRow>,
    /// The pointer moved into `under` while the lists took no pointer input.
    entered_unseen: bool,
}

impl Hover {
    /// Forgets the row, as the screen opens or the pointer leaves the window.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Notes what lies under the resting pointer after the lists moved under it (a scroll, a new
    /// selection, a transfer, the opening fade) or a click pointed at it: the pointer did not
    /// enter it.
    pub fn resample(&mut self, under: Option<PointedRow>) {
        if under != self.under {
            self.entered_unseen = false;
        }
        self.under = under;
    }

    /// Notes that the pointer moved onto `under` while the lists take no pointer input.
    pub fn rest_on_unseen(&mut self, under: Option<PointedRow>) {
        if under != self.under {
            self.entered_unseen = under.is_some();
            self.under = under;
        }
    }

    /// Notes that the pointer moved onto `under` (`None`: on no row); returns the row when the
    /// pointer just entered it.
    pub fn rest_on(&mut self, under: Option<PointedRow>) -> Option<PointedRow> {
        let entered = under.filter(|row| self.under != Some(*row) || self.entered_unseen);
        self.under = under;
        self.entered_unseen = false;
        entered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::container_menu::hints::test_layout;

    const LISTS: bool = false;
    const QUANTITY: bool = true;

    fn keys() -> ScreenKeys {
        ScreenKeys::new(KeyBindings::resolve(&test_layout()).unwrap())
    }

    fn event(code: KeyCode, pressed: bool) -> KeyEvent {
        KeyEvent {
            code,
            pressed,
            repeat: false,
            synthetic: false,
        }
    }

    fn repeat(code: KeyCode) -> KeyEvent {
        KeyEvent {
            repeat: true,
            ..event(code, true)
        }
    }

    fn synthetic(code: KeyCode, pressed: bool) -> KeyEvent {
        KeyEvent {
            synthetic: true,
            ..event(code, pressed)
        }
    }

    /// What pressing and then releasing `code` does on the lists: the press's and the release's
    /// action.
    fn tap(code: KeyCode) -> [Option<ScreenAction>; 2] {
        let mut keys = keys();
        [
            keys.action(event(code, true), LISTS),
            keys.action(event(code, false), LISTS),
        ]
    }

    #[test]
    fn the_hint_keys_of_the_movie_transfer_take_all_sort_and_close() {
        let press = |code| tap(code)[0];

        assert_eq!(press(KeyCode::Enter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::NumpadEnter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::Tab), Some(ScreenAction::Close));
        assert_eq!(press(KeyCode::KeyR), Some(ScreenAction::TakeAll));
        assert_eq!(press(KeyCode::KeyZ), Some(ScreenAction::Sort));
        assert_eq!(
            press(KeyCode::KeyX),
            Some(ScreenAction::Inactive(HintRole::Inspect))
        );
        assert_eq!(press(KeyCode::Escape), None);
        assert_eq!(press(KeyCode::KeyF), None);
    }

    #[test]
    fn the_keys_seen_in_the_original_move_filters_and_whole_stacks_and_t_q_and_paging_do_nothing() {
        let release = |code| tap(code)[1];

        assert_eq!(
            release(KeyCode::ArrowLeft),
            Some(ScreenAction::CycleFilter(-1))
        );
        assert_eq!(release(KeyCode::KeyA), Some(ScreenAction::CycleFilter(-1)));
        assert_eq!(
            release(KeyCode::ArrowRight),
            Some(ScreenAction::CycleFilter(1))
        );
        assert_eq!(release(KeyCode::KeyD), Some(ScreenAction::CycleFilter(1)));
        assert_eq!(tap(KeyCode::KeyE), [Some(ScreenAction::Transfer), None]);
        for nothing in [
            KeyCode::KeyT,
            KeyCode::KeyQ,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ] {
            assert_eq!(tap(nothing), [None, None], "{nothing:?}");
        }
    }

    #[test]
    fn a_filter_key_acts_when_released_as_the_movies_on_key_up_does() {
        let mut keys = keys();

        assert_eq!(keys.action(event(KeyCode::ArrowRight, true), LISTS), None);
        assert_eq!(keys.action(repeat(KeyCode::ArrowRight), LISTS), None);
        assert_eq!(
            keys.action(event(KeyCode::ArrowRight, false), LISTS),
            Some(ScreenAction::CycleFilter(1))
        );
    }

    #[test]
    fn a_release_whose_press_the_screen_never_saw_does_nothing() {
        let mut keys = keys();

        assert_eq!(
            keys.action(event(KeyCode::KeyD, false), LISTS),
            None,
            "held while the screen opened"
        );
        assert_eq!(keys.action(event(KeyCode::KeyD, true), LISTS), None);
        keys.forget_presses();
        assert_eq!(
            keys.action(event(KeyCode::KeyD, false), LISTS),
            None,
            "pressed in the screen's last session"
        );
    }

    #[test]
    fn a_key_held_in_the_quantity_menu_does_nothing_when_released_after_it_closed() {
        let mut keys = keys();

        assert_eq!(
            keys.action(event(KeyCode::KeyD, true), QUANTITY),
            Some(ScreenAction::Quantity(1))
        );
        assert_eq!(
            keys.action(event(KeyCode::KeyE, true), QUANTITY),
            Some(ScreenAction::AcceptQuantity)
        );
        assert_eq!(keys.action(event(KeyCode::KeyD, false), LISTS), None);
        assert_eq!(
            keys.action(event(KeyCode::KeyE, false), LISTS),
            None,
            "nor does the accept key, which acts when pressed"
        );
    }

    #[test]
    fn made_up_events_do_nothing_and_a_made_up_release_forgets_its_press() {
        let mut keys = keys();

        assert_eq!(keys.action(synthetic(KeyCode::Enter, true), LISTS), None);
        assert_eq!(keys.action(event(KeyCode::KeyD, true), LISTS), None);
        assert_eq!(
            keys.action(synthetic(KeyCode::KeyD, false), LISTS),
            None,
            "the focus left the window"
        );
        assert_eq!(
            keys.action(event(KeyCode::KeyD, false), LISTS),
            None,
            "the press was forgotten with the made-up release"
        );
    }

    #[test]
    fn the_open_quantity_menu_takes_its_own_keys_and_leaves_the_lists_alone() {
        let mut keys = keys();
        let mut press = |code| keys.action(event(code, true), QUANTITY);

        assert_eq!(press(KeyCode::KeyE), Some(ScreenAction::AcceptQuantity));
        assert_eq!(press(KeyCode::Tab), Some(ScreenAction::CancelQuantity));
        assert_eq!(press(KeyCode::ArrowLeft), Some(ScreenAction::Quantity(-1)));
        assert_eq!(press(KeyCode::KeyD), Some(ScreenAction::Quantity(1)));
        assert_eq!(press(KeyCode::Enter), Some(ScreenAction::AcceptQuantity));
        assert_eq!(
            press(KeyCode::NumpadEnter),
            Some(ScreenAction::AcceptQuantity)
        );
        assert_eq!(press(KeyCode::ArrowDown), None);
        assert_eq!(press(KeyCode::ArrowRight), Some(ScreenAction::Quantity(1)));
        assert_eq!(
            keys.action(repeat(KeyCode::ArrowRight), QUANTITY),
            Some(ScreenAction::Quantity(1)),
            "a held key repeats"
        );
    }

    #[test]
    fn up_and_down_move_the_selection_and_repeat_while_other_keys_do_not() {
        let mut keys = keys();

        assert_eq!(
            keys.action(event(KeyCode::ArrowUp, true), LISTS),
            Some(ScreenAction::Move(-1))
        );
        assert_eq!(
            keys.action(repeat(KeyCode::ArrowUp), LISTS),
            Some(ScreenAction::Move(-1))
        );
        assert_eq!(
            keys.action(event(KeyCode::KeyS, true), LISTS),
            Some(ScreenAction::Move(1))
        );
        assert_eq!(
            keys.action(event(KeyCode::Enter, true), LISTS),
            Some(ScreenAction::Transfer)
        );
        assert_eq!(keys.action(repeat(KeyCode::Enter), LISTS), None);
        assert_eq!(tap(KeyCode::Enter)[1], None);
    }

    #[test]
    fn a_repeat_whose_press_the_screen_never_saw_in_its_table_does_nothing() {
        let mut keys = keys();

        assert_eq!(
            keys.action(repeat(KeyCode::ArrowDown), LISTS),
            None,
            "held while the screen opened"
        );
        assert_eq!(
            keys.action(event(KeyCode::KeyD, true), QUANTITY),
            Some(ScreenAction::Quantity(1))
        );
        assert_eq!(
            keys.action(repeat(KeyCode::KeyD), QUANTITY),
            Some(ScreenAction::Quantity(1))
        );
        assert_eq!(keys.action(event(KeyCode::ArrowDown, true), QUANTITY), None);
        assert_eq!(
            keys.action(repeat(KeyCode::ArrowDown), LISTS),
            None,
            "pressed while the quantity menu was open"
        );
    }

    #[test]
    fn pc_keys_spelled_by_the_movie_name_keyboard_keys() {
        assert_eq!(key_codes_of("TAB"), Some(vec![KeyCode::Tab]));
        assert_eq!(key_codes_of("t"), Some(vec![KeyCode::KeyT]));
        assert_eq!(key_codes_of("LT"), None);
        assert!(is_controller_only("rt"));
        assert!(!is_controller_only("R"));
        assert_eq!(key_codes_of("PSN_A"), None);
    }

    #[test]
    fn a_hint_key_bound_to_two_actions_is_refused() {
        let layout = crate::rendering::container_menu::hints::layout_of(&[
            (HintRole::Accept, "S"),
            (HintRole::Exit, "TAB"),
        ]);

        assert_eq!(
            KeyBindings::resolve(&layout),
            Err(BindingError::Twice(KeyCode::KeyS))
        );
    }

    mod hover {
        use super::*;
        use crate::sim::SimWorld;
        use crate::sim::container_menu::tests::{GIZMO, SPROCKET, entry, world_looking_into_with};

        /// A transfer screen on a bin of a gizmo and a sprocket, focused on the bin's first row.
        fn open_on_two_stacks() -> SimWorld {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            sim.open_container_menu().unwrap();
            sim
        }

        fn row_of(sim: &SimWorld, pane: Pane, row: usize) -> PointedRow {
            let stack = sim.container_menu().unwrap().stacks(pane)[row].id;
            PointedRow { pane, row, stack }
        }

        /// Rests the pointer on `under` and points the screen at a row it entered.
        fn rest_on(hover: &mut Hover, sim: &mut SimWorld, under: Option<PointedRow>) {
            if let Some(row) = hover.rest_on(under) {
                sim.point_container_menu_at(row.pane, row.row);
            }
        }

        fn selected(sim: &SimWorld) -> (Pane, Option<usize>) {
            let menu = sim.container_menu().unwrap();
            (menu.focus, menu.selected(menu.focus))
        }

        #[test]
        fn a_move_within_a_row_keeps_the_selection_the_keys_moved() {
            let mut sim = open_on_two_stacks();
            let mut hover = Hover::default();
            let first = row_of(&sim, Pane::Container, 0);
            rest_on(&mut hover, &mut sim, Some(first));
            assert!(sim.move_container_menu_selection(1));

            rest_on(&mut hover, &mut sim, Some(first));

            assert_eq!(selected(&sim), (Pane::Container, Some(1)));
        }

        #[test]
        fn entering_another_row_selects_it() {
            let mut sim = open_on_two_stacks();
            let mut hover = Hover::default();
            let second = row_of(&sim, Pane::Container, 1);
            let player_row = row_of(&sim, Pane::Player, 0);
            rest_on(&mut hover, &mut sim, Some(second));
            assert_eq!(selected(&sim), (Pane::Container, Some(1)));

            rest_on(&mut hover, &mut sim, Some(player_row));

            assert_eq!(selected(&sim), (Pane::Player, Some(0)));
        }

        #[test]
        fn the_pointer_on_no_row_points_at_nothing() {
            let mut hover = Hover::default();

            assert_eq!(hover.rest_on(None), None);
        }

        #[test]
        fn a_row_left_and_entered_again_counts_as_entered() {
            let mut hover = Hover::default();
            let row = PointedRow {
                pane: Pane::Container,
                row: 0,
                stack: ItemId(1),
            };
            hover.rest_on(Some(row));
            hover.rest_on(None);
            assert_eq!(
                hover.rest_on(Some(row)),
                Some(row),
                "left and entered again"
            );
            hover.forget();
            assert_eq!(hover.rest_on(Some(row)), Some(row), "forgotten");
        }

        #[test]
        fn a_row_entered_while_the_quantity_menu_held_the_pointer_is_entered_at_the_next_move() {
            let mut hover = Hover::default();
            let first = PointedRow {
                pane: Pane::Container,
                row: 0,
                stack: ItemId(1),
            };
            let second = PointedRow {
                row: 1,
                stack: ItemId(2),
                ..first
            };
            hover.rest_on(Some(first));

            hover.rest_on_unseen(Some(second));
            hover.rest_on_unseen(Some(first));

            assert_eq!(hover.rest_on(Some(first)), Some(first));
            assert_eq!(hover.rest_on(Some(first)), None, "entered once");
        }

        #[test]
        fn a_nudge_while_the_quantity_menu_held_the_pointer_enters_nothing() {
            let mut hover = Hover::default();
            let row = PointedRow {
                pane: Pane::Container,
                row: 0,
                stack: ItemId(1),
            };
            hover.rest_on(Some(row));

            hover.rest_on_unseen(Some(row));

            assert_eq!(hover.rest_on(Some(row)), None);
        }

        #[test]
        fn a_row_the_lists_moved_under_the_resting_pointer_is_not_entered() {
            let mut hover = Hover::default();
            let row = PointedRow {
                pane: Pane::Container,
                row: 3,
                stack: ItemId(1),
            };
            let scrolled_in = PointedRow {
                row: 4,
                stack: ItemId(2),
                ..row
            };
            hover.rest_on(Some(row));

            hover.resample(Some(scrolled_in));

            assert_eq!(hover.rest_on(Some(scrolled_in)), None, "a nudge");
        }
    }
}
