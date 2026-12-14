//! The inputs of the quick-loot list. Which keys and wheel directions move its selection, by how
//! much, and that it stops at the first and the last stack instead of wrapping (the stop is the
//! sim's, see `SimWorld::move_quick_loot_selection`) are in this one place because none of them is
//! measured in the original yet. Assumption until a capture says otherwise: the arrow keys move it
//! one stack per press (the operating system's key repeat does not), and each whole wheel line
//! moves it one stack, away from the user towards the first stack. The key that opens the
//! transfer screen is the PC key the HUD movie's transfer hint names.

use winit::keyboard::KeyCode;

use super::container_menu::input::key_codes_of;
use crate::ui_layout::{LiteralKey, UiLayout, UiLayoutError, key_check_fields};

const HUD_MOVIE: &str = "HUDMenu";
/// How many hints the quick-loot widget creates.
const HINT_COUNT: usize = 3;
/// The label the widget creates its transfer hint with.
const TRANSFER_LABEL: &str = "$QuickContainerTransfer";

/// The labels and PC keys of the quick-loot widget's hints.
pub(super) struct TransferKeys {
    labels: LiteralKey,
    pc_keys: LiteralKey,
}

key_check_fields!(TransferKeys { labels, pc_keys });

pub(super) static TRANSFER_KEYS: TransferKeys = TransferKeys {
    labels: LiteralKey::texts(
        HUD_MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(0)",
        HINT_COUNT,
    ),
    pc_keys: LiteralKey::texts(
        HUD_MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(1)",
        HINT_COUNT,
    ),
};

/// The keys of the transfer hint's PC key.
pub(super) fn transfer_key_codes(layout: &UiLayout) -> Result<Vec<KeyCode>, UiLayoutError> {
    let keys = &TRANSFER_KEYS;
    let index = (0..HINT_COUNT)
        .map(|index| layout.lit_string(&keys.labels, index))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .position(|label| label == TRANSFER_LABEL)
        .ok_or_else(|| {
            UiLayoutError::unresolved(
                HUD_MOVIE,
                keys.labels.path,
                format!("the widget creates no '{TRANSFER_LABEL}' hint"),
            )
        })?;
    let pc_key = layout.lit_string(&keys.pc_keys, index)?;
    key_codes_of(&pc_key).ok_or_else(|| {
        UiLayoutError::unresolved(
            HUD_MOVIE,
            keys.pc_keys.path,
            format!("the transfer hint's key '{pc_key}' names no key of the keyboard"),
        )
    })
}

/// What the quick-loot list's input depends on outside the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListContext {
    pub walk_mode: bool,
    pub gameplay_input: bool,
    pub menu_open: bool,
    pub hud_visible: bool,
    /// A container is looked into, so the list shows.
    pub list_shown: bool,
}

/// Whether the list takes the inputs that move its selection and open the transfer screen: only
/// while it shows in walk-mode gameplay, with no menu over it and the HUD not hidden.
pub(super) fn list_takes_input(context: ListContext) -> bool {
    context.walk_mode
        && context.gameplay_input
        && !context.menu_open
        && context.hud_visible
        && context.list_shown
}

/// A key event as the window reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyEvent {
    pub pressed: bool,
    pub repeat: bool,
    /// Made up by the platform across a focus change.
    pub synthetic: bool,
}

/// Whether an event of the transfer key opens the transfer screen: a fresh press, neither
/// repeated nor made up, while the list takes input and no body is carried (the same key throws a
/// carried body). Assumption, unmeasured, pending vanilla capture: the screen opens on the
/// press, not on the release.
pub(super) fn opens_transfer(event: KeyEvent, carrying: bool, list_takes_input: bool) -> bool {
    event.pressed && !event.repeat && !event.synthetic && !carrying && list_takes_input
}

/// How many stacks a key press moves the selection down (negative: up), if the key moves it.
pub(super) fn key_step(code: KeyCode) -> Option<i32> {
    match code {
        KeyCode::ArrowUp => Some(-1),
        KeyCode::ArrowDown => Some(1),
        _ => None,
    }
}

/// How many stacks `lines` whole wheel lines (positive away from the user) move the selection
/// down.
pub(super) fn wheel_step(lines: i32) -> i32 {
    lines.saturating_neg()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrow_keys_move_one_stack_up_or_down_and_other_keys_do_not() {
        assert_eq!(key_step(KeyCode::ArrowUp), Some(-1));
        assert_eq!(key_step(KeyCode::ArrowDown), Some(1));
        for other in [
            KeyCode::KeyE,
            KeyCode::KeyR,
            KeyCode::KeyW,
            KeyCode::ArrowLeft,
        ] {
            assert_eq!(key_step(other), None, "{other:?}");
        }
    }

    #[test]
    fn the_list_takes_input_only_in_gameplay_without_a_menu_or_a_hidden_hud() {
        let live = ListContext {
            walk_mode: true,
            gameplay_input: true,
            menu_open: false,
            hud_visible: true,
            list_shown: true,
        };
        assert!(list_takes_input(live));
        for context in [
            ListContext {
                walk_mode: false,
                ..live
            },
            ListContext {
                gameplay_input: false,
                ..live
            },
            ListContext {
                menu_open: true,
                ..live
            },
            ListContext {
                hud_visible: false,
                ..live
            },
            ListContext {
                list_shown: false,
                ..live
            },
        ] {
            assert!(!list_takes_input(context), "{context:?}");
        }
    }

    #[test]
    fn only_a_fresh_press_over_the_list_without_a_carried_body_opens_the_transfer_screen() {
        let press = KeyEvent {
            pressed: true,
            repeat: false,
            synthetic: false,
        };
        assert!(opens_transfer(press, false, true));
        for (event, case) in [
            (
                KeyEvent {
                    pressed: false,
                    ..press
                },
                "release",
            ),
            (
                KeyEvent {
                    repeat: true,
                    ..press
                },
                "repeat",
            ),
            (
                KeyEvent {
                    synthetic: true,
                    ..press
                },
                "synthetic",
            ),
        ] {
            assert!(!opens_transfer(event, false, true), "{case}");
        }
        assert!(!opens_transfer(press, true, true), "carrying");
        assert!(!opens_transfer(press, false, false), "no list");
    }

    #[test]
    fn the_transfer_key_is_the_pc_key_of_the_widgets_transfer_hint() {
        let movie = crate::ui_layout::test_support::movie_json(
            HUD_MOVIE,
            &serde_json::json!({ "literals": {
                (TRANSFER_KEYS.labels.path): { "values": ["$TestTake", TRANSFER_LABEL, "$TestOther"] },
                (TRANSFER_KEYS.pc_keys.path): { "values": ["E", "R", "Space"] },
            }}),
        );
        let layout = crate::ui_layout::test_support::layout_with_movie(HUD_MOVIE, &movie);

        assert_eq!(transfer_key_codes(&layout).unwrap(), [KeyCode::KeyR]);
    }

    #[test]
    fn the_wheel_away_from_the_user_moves_towards_the_first_stack() {
        assert_eq!(wheel_step(1), -1);
        assert_eq!(wheel_step(-3), 3);
    }
}
