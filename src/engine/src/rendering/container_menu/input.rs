//! What the container screen's keys and wheel do. The keys of its hints are the PC keys the
//! movie's hint definitions name; the rest lives in the named tables below, none of it measured
//! in the original yet.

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
    /// Take or store the selected stack.
    Transfer,
    Close,
    /// A hint whose function is not built yet: its key does nothing.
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

/// What pressing a hint's key does, `None` for the quantity menu's hints, which only act while
/// that menu is open.
fn hint_action(role: HintRole) -> Option<ScreenAction> {
    match role {
        HintRole::SwitchToPlayer => Some(ScreenAction::SwitchTo(Pane::Player)),
        HintRole::SwitchToContainer => Some(ScreenAction::SwitchTo(Pane::Container)),
        HintRole::Accept => Some(ScreenAction::Transfer),
        HintRole::Exit => Some(ScreenAction::Close),
        HintRole::TakeAll | HintRole::EquipOrStore | HintRole::Sort | HintRole::Inspect => {
            Some(ScreenAction::Inactive(role))
        }
        HintRole::QuantityAccept | HintRole::QuantityCancel => None,
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BindingError {
    #[error("the hint key '{0}' names no key of the keyboard")]
    UnknownKey(String),
    #[error("{0:?} is bound to two actions")]
    Twice(KeyCode),
}

/// The screen's key table.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyBindings {
    keys: Vec<(KeyCode, ScreenAction)>,
}

impl KeyBindings {
    /// The selection keys and the keys of every hint that acts.
    pub fn resolve(hints: &HintLayout) -> Result<Self, BindingError> {
        let mut keys: Vec<(KeyCode, ScreenAction)> = SELECTION_KEYS
            .iter()
            .map(|(code, step)| (*code, ScreenAction::Move(*step)))
            .collect();
        for hint in hints.hints() {
            let Some(action) = hint_action(hint.role) else {
                continue;
            };
            let codes = key_codes_of(&hint.pc_key)
                .ok_or_else(|| BindingError::UnknownKey(hint.pc_key.clone()))?;
            for code in codes {
                if keys.iter().any(|(bound, _)| *bound == code) {
                    return Err(BindingError::Twice(code));
                }
                keys.push((code, action));
            }
        }
        Ok(Self { keys })
    }

    /// What a key event does: only presses act, and a repeat only moves the selection.
    pub fn action(&self, code: KeyCode, pressed: bool, repeat: bool) -> Option<ScreenAction> {
        let action = self
            .keys
            .iter()
            .find_map(|(bound, action)| (*bound == code).then_some(*action))?;
        let repeats = matches!(action, ScreenAction::Move(_));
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
    fn the_hint_keys_of_the_movie_switch_transfer_and_close() {
        let keys = bindings();
        let press = |code| keys.action(code, true, false);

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
        assert_eq!(
            press(KeyCode::KeyR),
            Some(ScreenAction::Inactive(HintRole::TakeAll))
        );
        assert_eq!(press(KeyCode::KeyE), None, "the quantity menu is closed");
        assert_eq!(press(KeyCode::KeyF), None);
    }

    #[test]
    fn up_and_down_move_the_selection_and_repeat_while_other_keys_do_not() {
        let keys = bindings();

        assert_eq!(
            keys.action(KeyCode::ArrowUp, true, true),
            Some(ScreenAction::Move(-1))
        );
        assert_eq!(
            keys.action(KeyCode::KeyS, true, false),
            Some(ScreenAction::Move(1))
        );
        assert_eq!(keys.action(KeyCode::Enter, true, true), None);
        assert_eq!(keys.action(KeyCode::Enter, false, false), None);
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
}
