//! What the container screen's keys and wheel do. The keys of its hints are the PC keys the
//! movie's hint definitions name; the rest lives in the named tables below, none of it measured
//! in the original yet. The quantity menu, while open, takes the keys of its own table.

use winit::keyboard::KeyCode;

use super::hints::{HintLayout, HintRole};
use crate::sim::container_menu::Pane;

/// What the screen asks of the sim, the sounds and the lid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenAction {
    /// Move the focused pane's selection by this many stacks down (negative: up).
    Move(i32),
    SwitchTo(Pane),
    /// The pointer rests on a row of a pane.
    PointAt(Pane, usize),
    /// Take or store the selected stack, or ask how many of it.
    Transfer,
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

/// Keys the movie leaves to the list it focuses: up and down move the selection. Assumption,
/// unmeasured, pending vanilla capture: the arrow keys and W and S, as the Pip-Boy's lists take
/// them, and a held key repeats.
const SELECTION_KEYS: [(KeyCode, i32); 4] = [
    (KeyCode::ArrowUp, -1),
    (KeyCode::KeyW, -1),
    (KeyCode::ArrowDown, 1),
    (KeyCode::KeyS, 1),
];

/// Keys that move the focused pane to its previous and next filter. Assumption, unmeasured,
/// pending vanilla capture: the movie's `onKeyUp` cycles the filter but its key codes are not in
/// the layout document, so the keys above the pane-switch keys A and D, Q and E, do.
const FILTER_KEYS: [(KeyCode, i32); 2] = [(KeyCode::KeyQ, -1), (KeyCode::KeyE, 1)];

/// Keys that change the quantity menu's count while it is open, and a held key repeats.
/// Assumption, unmeasured, pending vanilla capture: the menu's `onKeyDown` steps the count by one
/// either way but its key codes are not in the layout document, so the left and right keys of the
/// screen, the arrows and A and D, do.
const QUANTITY_KEYS: [(KeyCode, i64); 4] = [
    (KeyCode::ArrowLeft, -1),
    (KeyCode::KeyA, -1),
    (KeyCode::ArrowRight, 1),
    (KeyCode::KeyD, 1),
];

/// The PC keys of hints that name a controller trigger. Assumption, unmeasured, pending vanilla
/// capture: the movie names only the triggers for switching panes, so the left trigger is the
/// left arrow and A, the right trigger the right arrow and D.
const TRIGGER_KEYS: [(&str, &[KeyCode]); 2] = [
    ("LT", &[KeyCode::ArrowLeft, KeyCode::KeyA]),
    ("RT", &[KeyCode::ArrowRight, KeyCode::KeyD]),
];

/// The keys a hint's PC key, as the movie spells it, stands for.
pub fn key_codes_of(pc_key: &str) -> Option<Vec<KeyCode>> {
    if let Some((_, codes)) = TRIGGER_KEYS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(pc_key))
    {
        return Some(codes.to_vec());
    }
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
    /// The selection, filter and quantity keys and the keys of every hint.
    pub fn resolve(hints: &HintLayout) -> Result<Self, BindingError> {
        let mut lists = Vec::new();
        for (code, step) in SELECTION_KEYS {
            bind(&mut lists, code, ScreenAction::Move(step))?;
        }
        for (code, step) in FILTER_KEYS {
            bind(&mut lists, code, ScreenAction::CycleFilter(step))?;
        }
        let mut quantity = Vec::new();
        for (code, step) in QUANTITY_KEYS {
            bind(&mut quantity, code, ScreenAction::Quantity(step))?;
        }
        for hint in hints.hints() {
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

    /// What a key event does with the quantity menu open or not: only presses act, and a repeat
    /// only moves the selection or the count.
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

/// How much `lines` whole wheel lines (positive away from the user) change the quantity menu's
/// count. Assumption, unmeasured, pending vanilla capture: the menu's `onMouseWheel` steps the
/// count by one per line, up for a wheel turned away from the user.
pub fn wheel_quantity_step(lines: i32) -> i64 {
    i64::from(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::container_menu::hints::test_layout;

    fn bindings() -> KeyBindings {
        KeyBindings::resolve(&test_layout()).unwrap()
    }

    #[test]
    fn the_hint_keys_of_the_movie_switch_transfer_and_close() {
        let keys = bindings();
        let press = |code| keys.action(code, true, false, false);

        assert_eq!(press(KeyCode::Enter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::NumpadEnter), Some(ScreenAction::Transfer));
        assert_eq!(press(KeyCode::Tab), Some(ScreenAction::Close));
        assert_eq!(
            press(KeyCode::ArrowLeft),
            Some(ScreenAction::SwitchTo(Pane::Player))
        );
        assert_eq!(
            press(KeyCode::KeyD),
            Some(ScreenAction::SwitchTo(Pane::Container))
        );
        assert_eq!(press(KeyCode::KeyR), Some(ScreenAction::TakeAll));
        assert_eq!(press(KeyCode::KeyT), Some(ScreenAction::EquipOrStore));
        assert_eq!(press(KeyCode::KeyZ), Some(ScreenAction::Sort));
        assert_eq!(
            press(KeyCode::KeyX),
            Some(ScreenAction::Inactive(HintRole::Inspect))
        );
        assert_eq!(press(KeyCode::KeyQ), Some(ScreenAction::CycleFilter(-1)));
        assert_eq!(press(KeyCode::KeyE), Some(ScreenAction::CycleFilter(1)));
        assert_eq!(press(KeyCode::Escape), None);
        assert_eq!(press(KeyCode::KeyF), None);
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
        assert_eq!(
            key_codes_of("LT"),
            Some(vec![KeyCode::ArrowLeft, KeyCode::KeyA])
        );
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

    #[test]
    fn the_wheel_away_from_the_user_raises_the_quantity() {
        assert_eq!(wheel_quantity_step(1), 1);
        assert_eq!(wheel_quantity_step(-3), -3);
    }
}
