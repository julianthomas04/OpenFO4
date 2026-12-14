//! The inputs that move the quick-loot list's selection, all in this one place because none of
//! them is measured in the original yet: which keys and wheel directions move it, by how much, and
//! that it stops at the first and the last stack instead of wrapping (the stop is the sim's, see
//! `SimWorld::move_quick_loot_selection`). Assumption until a capture says otherwise: the arrow
//! keys move it one stack per press (the operating system's key repeat does not), and each whole
//! wheel line moves it one stack, away from the user towards the first stack.

use winit::keyboard::KeyCode;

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
    fn the_wheel_away_from_the_user_moves_towards_the_first_stack() {
        assert_eq!(wheel_step(1), -1);
        assert_eq!(wheel_step(-3), 3);
    }
}
