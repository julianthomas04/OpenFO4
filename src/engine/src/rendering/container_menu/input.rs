//! What the container screen's keys and wheel do. The keys of its hints are the PC keys the
//! movie's hint definitions name, except the controller triggers; the rest lives in the named
//! tables below, each marked measured in the original or not. The quantity menu, while open,
//! takes the keys of its own table.

use winit::keyboard::KeyCode;

use super::hints::{HintLayout, HintRole};
use crate::sim::container_menu::Pane;

/// What the screen asks of the sim, the sounds and the lid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenAction {
    /// Move the focused pane's selection by this many stacks down (negative: up).
    Move(i32),
    SwitchTo(Pane),
    /// Give the focus to the pane that does not have it.
    SwitchPanes,
    /// The pointer rests on a row of a pane.
    PointAt(Pane, usize),
    /// Take or store the selected stack, or ask how many of it.
    Transfer,
    /// Take or store the whole selected stack without asking how many.
    TransferWhole,
    TakeAll,
    /// Move the focused pane this many filters on (negative: back).
    CycleFilter(i32),
    Sort,
    /// Equip or take off the player's selected stack, or store all junk.
    EquipOrStore,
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

/// Keys that move the whole selected stack without the quantity menu. Measured in the original,
/// job 20261214-0953-cl_xfer_keys: E moved a stack of 6 at once, with no quantity menu.
const WHOLE_STACK_KEYS: [KeyCode; 1] = [KeyCode::KeyE];

/// A key that gives the focus to the other pane, so that a replay, which sends no pointer input,
/// can show both panes focused. Assumption, unmeasured: a capture aid only; the original
/// switched panes by no keyboard key tried (job 20261214-0953-cl_xfer_keys), its panes take the
/// focus from the pointer (`ItemList::mouse_over`) and when the focused list empties.
const PANE_SWITCH_KEY: KeyCode = KeyCode::KeyC;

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
/// panes, which the hints with these keys do.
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

/// Which key table a hint's key belongs to: the lists' or the open quantity menu's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    Lists,
    Quantity,
}

/// What pressing a hint's key does, and in which table. Assumption, unmeasured, pending vanilla
/// capture: only the hint keys exit; the movie handles a `Cancel` user event as well, but which
/// PC key raises it is not in the layout document. Inspect opens vanilla's 3D item view, which
/// is not built: its key does nothing.
fn hint_action(role: HintRole) -> (Table, ScreenAction) {
    let lists = |action| (Table::Lists, action);
    match role {
        HintRole::SwitchToPlayer => lists(ScreenAction::SwitchTo(Pane::Player)),
        HintRole::SwitchToContainer => lists(ScreenAction::SwitchTo(Pane::Container)),
        HintRole::Accept => lists(ScreenAction::Transfer),
        HintRole::TakeAll => lists(ScreenAction::TakeAll),
        HintRole::EquipOrStore => lists(ScreenAction::EquipOrStore),
        HintRole::Sort => lists(ScreenAction::Sort),
        HintRole::Exit => lists(ScreenAction::Close),
        HintRole::Inspect => lists(ScreenAction::Inactive(role)),
        HintRole::QuantityAccept => (Table::Quantity, ScreenAction::AcceptQuantity),
        HintRole::QuantityCancel => (Table::Quantity, ScreenAction::CancelQuantity),
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BindingError {
    #[error("the hint key '{0}' names no key of the keyboard")]
    UnknownKey(String),
    #[error("{0:?} is bound to two actions")]
    Twice(KeyCode),
}

/// The screen's key tables: one while the lists take input, one while the quantity menu is open.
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
    /// The selection, filter, whole-stack, pane-switch and quantity keys and the keyboard keys of
    /// every hint.
    pub fn resolve(hints: &HintLayout) -> Result<Self, BindingError> {
        let mut lists = Vec::new();
        for (code, step) in SELECTION_KEYS {
            bind(&mut lists, code, ScreenAction::Move(step))?;
        }
        for (code, step) in FILTER_KEYS {
            bind(&mut lists, code, ScreenAction::CycleFilter(step))?;
        }
        for code in WHOLE_STACK_KEYS {
            bind(&mut lists, code, ScreenAction::TransferWhole)?;
        }
        bind(&mut lists, PANE_SWITCH_KEY, ScreenAction::SwitchPanes)?;
        let mut quantity = Vec::new();
        for (code, step) in QUANTITY_KEYS {
            bind(&mut quantity, code, ScreenAction::Quantity(step))?;
        }
        for hint in hints.hints() {
            if is_controller_only(&hint.pc_key) {
                continue;
            }
            let (table, action) = hint_action(hint.role);
            let codes = key_codes_of(&hint.pc_key)
                .ok_or_else(|| BindingError::UnknownKey(hint.pc_key.clone()))?;
            let table = match table {
                Table::Lists => &mut lists,
                Table::Quantity => &mut quantity,
            };
            for code in codes {
                bind(table, code, action)?;
            }
        }
        Ok(Self { lists, quantity })
    }

    /// What a key event does with the quantity menu open or not: a filter key acts when released,
    /// every other key when pressed, and a repeat only moves the selection or the count.
    pub fn action(
        &self,
        code: KeyCode,
        pressed: bool,
        repeat: bool,
        quantity_open: bool,
    ) -> Option<ScreenAction> {
        let table = if quantity_open {
            &self.quantity
        } else {
            &self.lists
        };
        let action = table
            .iter()
            .find_map(|(bound, action)| (*bound == code).then_some(*action))?;
        if matches!(action, ScreenAction::CycleFilter(_)) {
            return (!pressed).then_some(action);
        }
        let repeats = matches!(action, ScreenAction::Move(_) | ScreenAction::Quantity(_));
        (pressed && (!repeat || repeats)).then_some(action)
    }
}

/// How many stacks `lines` whole wheel lines (positive away from the user) move the selection
/// down. Assumption, unmeasured, pending vanilla capture: each line moves it one stack, away
/// from the user towards the first, as in the quick-loot list.
pub fn wheel_step(lines: i32) -> i32 {
    lines.saturating_neg()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::container_menu::hints::test_layout;

    fn bindings() -> KeyBindings {
        KeyBindings::resolve(&test_layout()).unwrap()
    }

    #[test]
    fn the_hint_keys_of_the_movie_transfer_take_all_sort_and_close() {
        let keys = bindings();
        let press = |code| keys.action(code, true, false, false);

        assert_eq!(press(KeyCode::Enter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::NumpadEnter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::Tab), Some(ScreenAction::Close));
        assert_eq!(press(KeyCode::KeyR), Some(ScreenAction::TakeAll));
        assert_eq!(press(KeyCode::KeyT), Some(ScreenAction::EquipOrStore));
        assert_eq!(press(KeyCode::KeyZ), Some(ScreenAction::Sort));
        assert_eq!(
            press(KeyCode::KeyX),
            Some(ScreenAction::Inactive(HintRole::Inspect))
        );
        assert_eq!(press(KeyCode::Escape), None);
        assert_eq!(press(KeyCode::KeyF), None);
    }

    #[test]
    fn the_keys_seen_in_the_original_move_filters_and_whole_stacks_and_q_and_paging_do_nothing() {
        let keys = bindings();
        let release = |code| keys.action(code, false, false, false);
        let press = |code| keys.action(code, true, false, false);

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
        assert_eq!(press(KeyCode::KeyE), Some(ScreenAction::TransferWhole));
        assert_eq!(press(KeyCode::KeyQ), None);
        assert_eq!(press(KeyCode::PageUp), None);
        assert_eq!(press(KeyCode::PageDown), None);
    }

    #[test]
    fn a_filter_key_acts_when_released_as_the_movies_on_key_up_does() {
        let keys = bindings();

        assert_eq!(keys.action(KeyCode::ArrowRight, true, false, false), None);
        assert_eq!(keys.action(KeyCode::ArrowRight, true, true, false), None);
        assert_eq!(
            keys.action(KeyCode::ArrowRight, false, false, false),
            Some(ScreenAction::CycleFilter(1))
        );
    }

    #[test]
    fn the_trigger_hints_bind_no_keyboard_key_and_the_capture_aid_switches_panes() {
        let keys = bindings();
        let bound: Vec<ScreenAction> = keys.lists.iter().map(|(_, action)| *action).collect();

        assert!(!bound.contains(&ScreenAction::SwitchTo(Pane::Player)));
        assert!(!bound.contains(&ScreenAction::SwitchTo(Pane::Container)));
        assert_eq!(
            keys.action(PANE_SWITCH_KEY, true, false, false),
            Some(ScreenAction::SwitchPanes)
        );
    }

    #[test]
    fn the_open_quantity_menu_takes_its_own_keys_and_leaves_the_lists_alone() {
        let keys = bindings();
        let press = |code| keys.action(code, true, false, true);

        assert_eq!(press(KeyCode::KeyE), Some(ScreenAction::AcceptQuantity));
        assert_eq!(press(KeyCode::Tab), Some(ScreenAction::CancelQuantity));
        assert_eq!(press(KeyCode::ArrowLeft), Some(ScreenAction::Quantity(-1)));
        assert_eq!(press(KeyCode::KeyD), Some(ScreenAction::Quantity(1)));
        assert_eq!(press(KeyCode::Enter), None);
        assert_eq!(press(KeyCode::ArrowDown), None);
        assert_eq!(
            keys.action(KeyCode::ArrowRight, true, true, true),
            Some(ScreenAction::Quantity(1)),
            "a held key repeats"
        );
    }

    #[test]
    fn up_and_down_move_the_selection_and_repeat_while_other_keys_do_not() {
        let keys = bindings();

        assert_eq!(
            keys.action(KeyCode::ArrowUp, true, true, false),
            Some(ScreenAction::Move(-1))
        );
        assert_eq!(
            keys.action(KeyCode::KeyS, true, false, false),
            Some(ScreenAction::Move(1))
        );
        assert_eq!(keys.action(KeyCode::Enter, true, true, false), None);
        assert_eq!(keys.action(KeyCode::Enter, false, false, false), None);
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

    #[test]
    fn the_wheel_away_from_the_user_moves_towards_the_first_stack() {
        assert_eq!(wheel_step(1), -1);
        assert_eq!(wheel_step(-2), 2);
    }
}
